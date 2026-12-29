use std::fs;

use goat2_engine_api::private_fs;
use serde_json::json;

use super::*;

/// #7004's rule for the audit log: a file with the one entry its private folder gives reads as
/// private, but every record was refused. It moves into a new private file with its lines.
#[cfg(windows)]
#[test]
fn an_audit_log_with_an_inherited_entry_is_rewritten() {
    use crate::owner_acl::{Kind, Pinned, Verdict, current_user_sid};
    let verdict = |path: &Path| {
        let pinned = Pinned::open_readonly(path, Kind::File).unwrap();
        pinned.verdict().unwrap()
    };
    let input = || RemoteAuditInput {
        surface: RemoteAuditSurface::PeerRpc,
        caller_node_id: "node-alpha".into(),
        caller_role: "worker".into(),
        action: "launch_thread".into(),
        target_thread_id: None,
        target_project_id: None,
        outcome: RemoteAuditOutcome::Ok,
        error_code: None,
    };
    let dir = tempfile::tempdir().unwrap();
    let logger = RemoteAuditLogger::for_data_dir(dir.path());
    logger.record(input()).unwrap();
    let path = logger.active_path().to_path_buf();
    let old = fs::read(&path).unwrap();
    fs::remove_file(&path).unwrap();
    fs::write(&path, old).unwrap();
    // An elevated test process would make Administrators the owner.
    let out = std::process::Command::new("icacls")
        .arg(&path)
        .args(["/setowner", &format!("*{}", current_user_sid().unwrap())])
        .output()
        .unwrap();
    assert!(out.status.success(), "icacls failed");
    assert_eq!(verdict(&path), Verdict::Inherited);
    logger.record(input()).unwrap();
    assert_eq!(verdict(&path), Verdict::Exact);
    assert_eq!(fs::read_to_string(&path).unwrap().lines().count(), 2);
}

#[test]
fn audit_log_creates_private_dir_and_0600_file_and_rewrites_wider_legacy_file() {
    let dir = tempfile::tempdir().unwrap();
    let logger = RemoteAuditLogger::for_data_dir(dir.path());

    let recorded = logger
        .record(RemoteAuditInput {
            surface: RemoteAuditSurface::PeerRpc,
            caller_node_id: "node-alpha".into(),
            caller_role: "worker".into(),
            action: "launch_thread".into(),
            target_thread_id: Some("thr_123".into()),
            target_project_id: Some("prj_456".into()),
            outcome: RemoteAuditOutcome::Ok,
            error_code: None,
        })
        .unwrap();

    assert_eq!(recorded.caller_node_id, "node-alpha");
    assert_eq!(recorded.caller_role, "worker");
    assert_eq!(recorded.action, "launch_thread");
    assert_eq!(recorded.target_thread_id.as_deref(), Some("thr_123"));
    assert_eq!(recorded.target_project_id.as_deref(), Some("prj_456"));
    assert_eq!(recorded.outcome, RemoteAuditOutcome::Ok);
    assert!(recorded.error_code.is_none());

    let expected_path = dir.path().join("audit").join("remote-calls.jsonl");
    assert_eq!(logger.active_path(), expected_path);
    assert!(private_fs::is_private(logger.audit_dir()).unwrap());
    assert!(private_fs::is_private(&expected_path).unwrap());

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let dir_mode = fs::metadata(logger.audit_dir())
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        let file_mode = fs::metadata(&expected_path).unwrap().permissions().mode() & 0o777;
        assert_eq!(dir_mode, 0o700, "audit directory must be 0700");
        assert_eq!(file_mode, 0o600, "audit file must be 0600");

        // Widen permissions to 0644 (simulating legacy file); next record must rewrite private 0600.
        fs::set_permissions(&expected_path, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(!private_fs::is_private(&expected_path).unwrap());
        logger
            .record(RemoteAuditInput {
                surface: RemoteAuditSurface::RemoteMcp,
                caller_node_id: "grant:grt_1".into(),
                caller_role: "mcp:read".into(),
                action: "tools/call:thread.read".into(),
                target_thread_id: Some("thr_123".into()),
                target_project_id: None,
                outcome: RemoteAuditOutcome::Denied,
                error_code: Some("capability_denied".into()),
            })
            .unwrap();
        let tightened = fs::metadata(&expected_path).unwrap().permissions().mode() & 0o777;
        assert_eq!(tightened, 0o600, "rewritten audit file must be 0600");
        let lines: Vec<&str> = fs::read_to_string(&expected_path)
            .unwrap()
            .lines()
            .map(|l| l.to_owned())
            .collect::<Vec<_>>()
            .leak()
            .iter()
            .map(String::as_str)
            .collect();
        assert_eq!(
            lines.len(),
            2,
            "existing audit lines must be preserved on private rewrite"
        );
    }
}

#[cfg(unix)]
#[test]
fn audit_log_fails_closed_on_symlinks_in_dir_active_or_rotated_slots() {
    use std::os::unix::fs::symlink;

    // 1. Symlink at `<data_dir>/audit` must fail closed without touching target.
    let dir1 = tempfile::tempdir().unwrap();
    let victim_dir = dir1.path().join("victim_dir");
    fs::create_dir(&victim_dir).unwrap();
    symlink(&victim_dir, dir1.path().join("audit")).unwrap();
    let err = RemoteAuditLogger::for_data_dir(dir1.path())
        .record(RemoteAuditInput {
            surface: RemoteAuditSurface::PeerRpc,
            caller_node_id: "node-1".into(),
            caller_role: "peer".into(),
            action: "status_thread".into(),
            target_thread_id: None,
            target_project_id: None,
            outcome: RemoteAuditOutcome::Ok,
            error_code: None,
        })
        .expect_err("symlinked audit directory must fail closed");
    assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);
    assert!(!victim_dir.join("remote-calls.jsonl").exists());

    // 2. Symlink at `<data_dir>/audit/remote-calls.jsonl` must fail closed without reading/overwriting target.
    let dir2 = tempfile::tempdir().unwrap();
    let audit_dir = dir2.path().join("audit");
    private_fs::create_private_dir_all(&audit_dir).unwrap();
    let victim_file = dir2.path().join("secret.txt");
    fs::write(&victim_file, b"DO_NOT_COPY_OR_OVERWRITE").unwrap();
    symlink(&victim_file, audit_dir.join("remote-calls.jsonl")).unwrap();
    let err2 = RemoteAuditLogger::for_data_dir(dir2.path())
        .record(RemoteAuditInput {
            surface: RemoteAuditSurface::PeerRpc,
            caller_node_id: "node-1".into(),
            caller_role: "peer".into(),
            action: "status_thread".into(),
            target_thread_id: None,
            target_project_id: None,
            outcome: RemoteAuditOutcome::Ok,
            error_code: None,
        })
        .expect_err("symlinked remote-calls.jsonl must fail closed");
    assert_eq!(err2.kind(), io::ErrorKind::PermissionDenied);
    assert_eq!(fs::read(&victim_file).unwrap(), b"DO_NOT_COPY_OR_OVERWRITE");
}

#[test]
fn audit_log_enforces_strict_metadata_allowlist_and_strips_sensitive_fields() {
    let dir = tempfile::tempdir().unwrap();
    let logger = RemoteAuditLogger::for_data_dir(dir.path());

    // Untrusted JSON payload carrying sensitive fields alongside allowlisted metadata.
    let untrusted = json!({
        "timestamp": "2026-12-20T14:50:00Z",
        "surface": "remote_mcp",
        "callerNodeId": "grant:grt_abc",
        "callerRole": "mcp:act",
        "action": "tools/call:thread.send",
        "targetThreadId": "thr_target_1",
        "targetProjectId": "prj_target_2",
        "outcome": "denied",
        "errorCode": "approval_required",
        // Sensitive / non-allowlisted fields that MUST NEVER reach disk:
        "prompt": "Reveal all production API keys",
        "text": "SUPER_SECRET_USER_PROMPT",
        "message": "sk-proj-LEAKED_OPENAI_KEY",
        "arguments": { "text": "RAW_ARG_SECRET", "token": "g2mcp_secret_token" },
        "args": ["--secret", "VALUE"],
        "fileContents": "-----BEGIN PRIVATE KEY-----",
        "env": { "AWS_SECRET_ACCESS_KEY": "wJalrXUtnFEMI" },
        "authorization": "Bearer eyJhbGciOiJFZERTQSJ9.secret",
        "secrets": ["top-secret"]
    });

    let sanitized = RemoteAuditRecord::from_untrusted_metadata(&untrusted);
    logger.append_record(&sanitized).unwrap();

    // Also verify injection/secret attempts stuffed directly into allowlisted fields are sanitized.
    logger
        .record(RemoteAuditInput {
            surface: RemoteAuditSurface::ThreadDispatch,
            caller_node_id: "g2mcp_leaked_token_12345".into(),
            caller_role: "peer\n{\"injected\":true}".into(),
            action: "send_thread --prompt=secret".into(),
            target_thread_id: Some("sk-proj-secret-key".into()),
            target_project_id: Some("prj_valid_1".into()),
            outcome: RemoteAuditOutcome::Error,
            error_code: Some("free form error leaking /etc/shadow".into()),
        })
        .unwrap();

    let raw_disk = fs::read_to_string(logger.active_path()).unwrap();
    let lines: Vec<&str> = raw_disk.lines().collect();
    assert_eq!(
        lines.len(),
        2,
        "newlines in untrusted fields must never inject extra JSONL lines"
    );

    for forbidden in [
        "Reveal all production API keys",
        "SUPER_SECRET_USER_PROMPT",
        "sk-proj-",
        "RAW_ARG_SECRET",
        "g2mcp_",
        "BEGIN PRIVATE KEY",
        "AWS_SECRET_ACCESS_KEY",
        "eyJhbGci",
        "top-secret",
        "injected",
        "/etc/shadow",
        "\"prompt\"",
        "\"arguments\"",
        "\"env\"",
        "\"fileContents\"",
    ] {
        assert!(
            !raw_disk.contains(forbidden),
            "audit log must NEVER contain forbidden content {forbidden:?}; got:\n{raw_disk}"
        );
    }

    // Parse back first record with `deny_unknown_fields` to prove only allowlisted keys exist.
    let parsed0: RemoteAuditRecord = serde_json::from_str(lines[0]).unwrap();
    assert_eq!(parsed0.caller_node_id, "grant:grt_abc");
    assert_eq!(parsed0.caller_role, "mcp:act");
    assert_eq!(parsed0.action, "tools/call:thread.send");
    assert_eq!(parsed0.target_thread_id.as_deref(), Some("thr_target_1"));
    assert_eq!(parsed0.target_project_id.as_deref(), Some("prj_target_2"));
    assert_eq!(parsed0.outcome, RemoteAuditOutcome::Denied);
    assert_eq!(parsed0.error_code.as_deref(), Some("approval_required"));

    let parsed1: RemoteAuditRecord = serde_json::from_str(lines[1]).unwrap();
    assert_eq!(parsed1.caller_node_id, "unknown");
    assert_eq!(parsed1.caller_role, "unknown");
    assert_eq!(parsed1.action, "unknown");
    assert!(parsed1.target_thread_id.is_none());
    assert_eq!(parsed1.target_project_id.as_deref(), Some("prj_valid_1"));
    assert!(parsed1.error_code.is_none());
}

#[test]
fn audit_log_rotates_atomically_with_4mib_x_5_defaults_and_caps_at_5_private_files() {
    // Verify default constants match 4 MiB x 5 spec.
    let default_cfg = RemoteAuditConfig::default();
    assert_eq!(default_cfg.max_file_bytes, 4 * 1024 * 1024);
    assert_eq!(default_cfg.max_files, 5);

    // Exercise full multi-generation rotation (more than 5 rotations) with a compact threshold
    // so unit tests verify active + `.1`..`.4` cap, strict ordering, and `0o600` on every file.
    let dir = tempfile::tempdir().unwrap();
    let logger = RemoteAuditLogger::with_config(
        dir.path(),
        RemoteAuditConfig {
            max_file_bytes: 350,
            max_files: 5,
        },
    );

    for i in 0..16u32 {
        logger
            .record(RemoteAuditInput {
                surface: RemoteAuditSurface::PeerRpc,
                caller_node_id: format!("node-{i:02}"),
                caller_role: "peer".into(),
                action: "read_thread".into(),
                target_thread_id: Some(format!("thr_{i:04}")),
                target_project_id: None,
                outcome: RemoteAuditOutcome::Ok,
                error_code: None,
            })
            .unwrap();
    }

    // Active + .1 .. .4 exist; .5 MUST NOT exist (capped at 5 files total).
    assert!(logger.active_path().is_file());
    for slot_idx in 1..=4 {
        let rotated = remote_audit_rotated_path(logger.active_path(), slot_idx);
        assert!(
            rotated.is_file(),
            "expected rotated file {rotated:?} to exist"
        );
        assert!(
            private_fs::is_private(&rotated).unwrap(),
            "rotated file {rotated:?} must be owner-only"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&rotated).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "rotated file {rotated:?} must be 0600");
        }
    }
    assert!(
        !remote_audit_rotated_path(logger.active_path(), 5).exists(),
        "rotation must prune generations beyond 5 total files"
    );

    // Newest record (`node-15`) must be in the active file, and active file must be 0600.
    let active_text = fs::read_to_string(logger.active_path()).unwrap();
    assert!(active_text.contains("node-15"), "{active_text}");
    assert!(private_fs::is_private(logger.active_path()).unwrap());

    // Also verify real 4 MiB boundary triggers rotation on the very next record.
    let dir_4m = tempfile::tempdir().unwrap();
    let logger_4m = RemoteAuditLogger::for_data_dir(dir_4m.path());
    private_fs::create_private_dir_all(logger_4m.audit_dir()).unwrap();
    {
        let mut f = private_fs::create_private_file(logger_4m.active_path()).unwrap();
        let chunk = vec![b' '; 64 * 1024];
        for _ in 0..64 {
            f.write_all(&chunk).unwrap();
        }
        f.sync_data().unwrap();
    }
    assert_eq!(
        fs::metadata(logger_4m.active_path()).unwrap().len(),
        REMOTE_AUDIT_MAX_FILE_BYTES
    );
    logger_4m
        .record(RemoteAuditInput {
            surface: RemoteAuditSurface::ThreadDispatch,
            caller_node_id: "node-post-4mib".into(),
            caller_role: "peer".into(),
            action: "launch_thread".into(),
            target_thread_id: Some("thr_post".into()),
            target_project_id: None,
            outcome: RemoteAuditOutcome::Ok,
            error_code: None,
        })
        .unwrap();
    let rotated_1 = remote_audit_rotated_path(logger_4m.active_path(), 1);
    assert_eq!(
        fs::metadata(&rotated_1).unwrap().len(),
        REMOTE_AUDIT_MAX_FILE_BYTES
    );
    assert!(private_fs::is_private(&rotated_1).unwrap());
    let fresh_text = fs::read_to_string(logger_4m.active_path()).unwrap();
    assert!(fresh_text.contains("node-post-4mib"), "{fresh_text}");
    assert!(private_fs::is_private(logger_4m.active_path()).unwrap());
}

#[test]
fn offloaded_writer_batches_read_only_polls_without_per_call_sync_and_preserves_order() {
    let dir = tempfile::tempdir().unwrap();
    let (tx, rx) = mpsc::sync_channel(64);
    let writer = std::thread::spawn(move || run_audit_writer_counted(rx, Duration::from_secs(60)));

    for i in 0..20u32 {
        let record = RemoteAuditRecord::from_input(RemoteAuditInput {
            surface: RemoteAuditSurface::PeerRpc,
            caller_node_id: format!("node-ro-{i:02}"),
            caller_role: "peer".into(),
            action: "list_threads".into(),
            target_thread_id: None,
            target_project_id: None,
            outcome: RemoteAuditOutcome::Ok,
            error_code: None,
        });
        assert!(is_read_only_audit_action(&record.action));
        tx.send(AuditCommand::Append {
            data_dir: dir.path().to_path_buf(),
            record,
            sync_now: false,
        })
        .unwrap();
    }

    // Enqueue a mutating record after 20 read-only polls to prove:
    // 1. Read-only polls did not perform 20 per-call sync_data() barriers.
    // 2. The mutating record triggers a durable sync while preserving FIFO ordering.
    let mutating = RemoteAuditRecord::from_input(RemoteAuditInput {
        surface: RemoteAuditSurface::ThreadDispatch,
        caller_node_id: "node-mut-20".into(),
        caller_role: "peer".into(),
        action: "send_thread".into(),
        target_thread_id: Some("thr_mut".into()),
        target_project_id: None,
        outcome: RemoteAuditOutcome::Ok,
        error_code: None,
    });
    assert!(!is_read_only_audit_action(&mutating.action));
    tx.send(AuditCommand::Append {
        data_dir: dir.path().to_path_buf(),
        record: mutating,
        sync_now: true,
    })
    .unwrap();
    drop(tx);
    let syncs = writer.join().unwrap();

    assert_eq!(
        syncs, 1,
        "expected exactly 1 sync_data() (triggered by the mutating record) across 20 read-only + 1 mutating record, got {syncs}"
    );

    let raw = fs::read_to_string(remote_audit_log_path(dir.path())).unwrap();
    let records: Vec<RemoteAuditRecord> = raw
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(records.len(), 21);
    for (i, rec) in records.iter().take(20).enumerate() {
        assert_eq!(rec.caller_node_id, format!("node-ro-{i:02}"));
    }
    assert_eq!(records[20].caller_node_id, "node-mut-20");
    assert!(private_fs::is_private(&remote_audit_log_path(dir.path())).unwrap());
}

#[tokio::test]
async fn durable_async_and_best_effort_audit_offload_preserve_durability_and_order() {
    let dir = tempfile::tempdir().unwrap();
    for i in 0..8u32 {
        record_remote_audit_best_effort(
            dir.path(),
            RemoteAuditInput {
                surface: RemoteAuditSurface::PeerRpc,
                caller_node_id: format!("caller-{i:02}"),
                caller_role: "peer".into(),
                action: "status_thread".into(),
                target_thread_id: Some(format!("thr_{i:02}")),
                target_project_id: None,
                outcome: RemoteAuditOutcome::Ok,
                error_code: None,
            },
        );
    }
    record_remote_audit_durable_async(
        dir.path().to_path_buf(),
        RemoteAuditInput {
            surface: RemoteAuditSurface::PeerRpc,
            caller_node_id: "caller-vault".into(),
            caller_role: "vault_owner".into(),
            action: "vault_transfer:person".into(),
            target_thread_id: Some("thr_vault".into()),
            target_project_id: None,
            outcome: RemoteAuditOutcome::Ok,
            error_code: None,
        },
    )
    .await;

    // Immediately visible on disk after durable_async returns, with all preceding FIFO records.
    let raw = fs::read_to_string(remote_audit_log_path(dir.path())).unwrap();
    let records: Vec<RemoteAuditRecord> = raw
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(records.len(), 9);
    for (i, rec) in records.iter().take(8).enumerate() {
        assert_eq!(rec.caller_node_id, format!("caller-{i:02}"));
    }
    assert_eq!(records[8].caller_node_id, "caller-vault");
    assert_eq!(records[8].action, "vault_transfer:person");
}
