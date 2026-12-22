use super::*;
use serde_json::json;

#[test]
fn rejects_symlink_script_and_sha256_mismatch_and_oversized_payload() {
    let dir = tempfile::tempdir().expect("tempdir");
    let real = dir.path().join("real.sh");
    std::fs::write(&real, "echo ok\n").expect("write");

    // Wrong SHA-256 fails closed.
    let bad_hash = "0".repeat(64);
    let err = verify_and_stage_workflow(
        &WorkflowScriptSource::File {
            path: real.clone(),
            expected_sha256: bad_hash,
        },
        &json!({}),
    )
    .err()
    .expect("wrong hash must fail");
    assert_eq!(err.code(), ERR_WORKFLOW_SCRIPT_HASH_MISMATCH);

    // Oversized input payload (> 1 MiB) fails closed.
    let big = json!({ "data": "A".repeat(WORKFLOW_MAX_PAYLOAD_BYTES + 64) });
    let err = verify_and_stage_workflow(
        &WorkflowScriptSource::Inline {
            content: "echo ok".into(),
            expected_sha256: None,
            extension: Some("sh".into()),
        },
        &big,
    )
    .err()
    .expect("oversized payload must fail");
    assert_eq!(err.code(), ERR_WORKFLOW_PAYLOAD_TOO_LARGE);

    // Oversized inline script (> 1 MiB) fails closed.
    let err = verify_and_stage_workflow(
        &WorkflowScriptSource::Inline {
            content: "x".repeat(WORKFLOW_MAX_PAYLOAD_BYTES + 1),
            expected_sha256: None,
            extension: Some("sh".into()),
        },
        &json!({}),
    )
    .err()
    .expect("oversized script must fail");
    assert_eq!(err.code(), ERR_WORKFLOW_PAYLOAD_TOO_LARGE);

    #[cfg(unix)]
    {
        let link = dir.path().join("link.sh");
        std::os::unix::fs::symlink(&real, &link).expect("symlink");
        let good_hash = sha256_hex(b"echo ok\n");
        let err = verify_and_stage_workflow(
            &WorkflowScriptSource::File {
                path: link,
                expected_sha256: good_hash,
            },
            &json!({}),
        )
        .err()
        .expect("symlink script must be rejected");
        assert_eq!(err.code(), ERR_WORKFLOW_SYMLINK_REJECTED);
    }
}

#[test]
fn staging_is_immutable_and_cleans_up_cleanly_on_drop() {
    let dir = tempfile::tempdir().expect("tempdir");
    let script = dir.path().join("ok.sh");
    let content = b"echo hello\n";
    std::fs::write(&script, content).expect("write");
    let hash = sha256_hex(content);

    let stage_path = {
        let staged = verify_and_stage_workflow(
            &WorkflowScriptSource::File {
                path: script.clone(),
                expected_sha256: hash.clone(),
            },
            &json!({ "k": "v" }),
        )
        .expect("stage ok");
        assert_eq!(staged.script_sha256(), hash);
        // Mutate original workspace file AFTER staging: staged copy stays untouched!
        std::fs::write(&script, b"echo PWNED\n").expect("tamper original");
        let staged_bytes = std::fs::read(staged.script_path()).expect("read staged");
        assert_eq!(staged_bytes, content);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let dir_mode = std::fs::metadata(staged.staging_dir())
                .expect("dir meta")
                .permissions()
                .mode()
                & 0o777;
            let file_mode = std::fs::metadata(staged.script_path())
                .expect("file meta")
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(dir_mode, 0o500);
            assert_eq!(file_mode, 0o400);
        }
        staged.staging_dir().to_path_buf()
    };
    assert!(
        !stage_path.exists(),
        "Drop must chmod 0o700 and remove immutable staging dir cleanly"
    );
}

#[test]
fn rejects_dangerous_env_override_keys_fail_closed() {
    let ws = tempfile::tempdir().expect("ws");
    let staged = verify_and_stage_workflow(
        &WorkflowScriptSource::Inline {
            content: "echo ok".into(),
            expected_sha256: None,
            extension: Some("sh".into()),
        },
        &json!({}),
    )
    .expect("stage");
    let scratch = SandboxTempDir::create().expect("scratch");
    let interp = std::env::current_exe().expect("absolute exe path");
    let req = WorkflowRunRequest {
        interpreter: interp,
        interpreter_args: Vec::new(),
        script: WorkflowScriptSource::Inline {
            content: "echo ok".into(),
            expected_sha256: None,
            extension: Some("sh".into()),
        },
        payload: json!({}),
        workspace_root: ws.path().to_path_buf(),
        allow_workspace_write: false,
        network: WorkflowNetworkMode::Deny,
        extra_access: Default::default(),
        timeout: Duration::from_secs(5),
        limits: WorkflowResourceLimits::default(),
        launcher_bin: None,
        env_overrides: vec![("LD_PRELOAD".into(), "/tmp/evil.so".into())],
    };
    let err = build_workflow_sandbox_policy(&req, &staged, &scratch)
        .expect_err("LD_PRELOAD must be rejected");
    assert_eq!(err.code(), ERR_WORKFLOW_INVALID_INPUT);
    assert!(
        err.to_string().contains("LD_PRELOAD"),
        "expected LD_PRELOAD reason, got: {err}"
    );
}

#[cfg(unix)]
#[test]
fn rejects_intermediate_parent_symlink_escape_in_workspace() {
    let ws = tempfile::tempdir().expect("ws");
    let outside = tempfile::tempdir().expect("outside");
    let secret_script = outside.path().join("outside.sh");
    let content = b"echo ESCAPED\n";
    std::fs::write(&secret_script, content).expect("write outside");
    let hash = sha256_hex(content);

    // Swap an intermediate workspace subdir for a symlink pointing outside the workspace.
    let sub_link = ws.path().join("sub");
    std::os::unix::fs::symlink(outside.path(), &sub_link).expect("symlink dir");

    let err = verify_and_stage_workflow_in_workspace(
        Some(ws.path()),
        &WorkflowScriptSource::File {
            path: PathBuf::from("sub/outside.sh"),
            expected_sha256: hash,
        },
        &json!({}),
    )
    .err()
    .expect("intermediate symlink dir must fail closed");
    assert_eq!(err.code(), ERR_WORKFLOW_SYMLINK_REJECTED);

    // A workspace FIFO must fail closed immediately without blocking (O_NONBLOCK).
    let fifo = ws.path().join("pipe.sh");
    let fifo_c = std::ffi::CString::new(fifo.to_str().unwrap()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(fifo_c.as_ptr(), 0o600) }, 0);
    let err = verify_and_stage_workflow_in_workspace(
        Some(ws.path()),
        &WorkflowScriptSource::File {
            path: PathBuf::from("pipe.sh"),
            expected_sha256: "0".repeat(64),
        },
        &json!({}),
    )
    .err()
    .expect("FIFO scriptPath must fail closed without blocking");
    assert_eq!(err.code(), ERR_WORKFLOW_SYMLINK_REJECTED);
}

#[cfg(unix)]
#[test]
fn asked_paths_ports_and_scratch_reach_the_policy() {
    use crate::sandbox::{
        FilesystemAccessDecision, FilesystemAskAccess, FilesystemAskGrant, FilesystemAskOutcome,
        FilesystemAskRule,
    };
    use crate::workflow_access::{
        MAX_WORKFLOW_ASKS, evaluate_workflow_asks, resolve_workflow_asks,
    };

    let dir = tempfile::tempdir().unwrap();
    let base = std::fs::canonicalize(dir.path()).unwrap();
    for name in ["ws", "data"] {
        std::fs::create_dir(base.join(name)).unwrap();
    }
    std::os::unix::fs::symlink(base.join("data"), base.join("link")).unwrap();
    let ask = |name: &str, access, recursive| FilesystemAskRule {
        path: base.join(name),
        access,
        recursive,
    };
    let ws = base.join("ws");
    // The card names the real folder, not the link to it.
    let asks = resolve_workflow_asks(&[ask("link", FilesystemAskAccess::Read, true)]);
    assert_eq!(asks[0].path, base.join("data"));
    let mut decisions = evaluate_workflow_asks(&ws, false, &asks).unwrap();
    assert!(matches!(decisions[0], FilesystemAccessDecision::Ask { .. }));
    // A path that became a link after it was resolved is not what the person saw.
    let swapped = [ask("link", FilesystemAskAccess::Read, true)];
    let late = evaluate_workflow_asks(&ws, false, &swapped).unwrap();
    assert!(
        matches!(late[0], FilesystemAccessDecision::Deny { .. }),
        "{late:?}"
    );
    let in_workspace = [ask("ws", FilesystemAskAccess::Write, true)];
    let decide = |write| {
        evaluate_workflow_asks(&ws, write, &in_workspace)
            .unwrap()
            .remove(0)
    };
    assert_eq!(decide(true), FilesystemAccessDecision::Allow);
    assert!(matches!(
        decide(false),
        FilesystemAccessDecision::Ask { .. }
    ));
    let many = vec![asks[0].clone(); MAX_WORKFLOW_ASKS + 1];
    assert!(evaluate_workflow_asks(&ws, false, &many).is_err());

    let grant = FilesystemAskGrant::from_answer(
        decisions.remove(0),
        FilesystemAskOutcome::ApprovedByPerson,
    );
    let mut req = WorkflowRunRequest {
        interpreter: PathBuf::from("/bin/sh"),
        interpreter_args: Vec::new(),
        script: WorkflowScriptSource::Inline {
            content: "echo ok".into(),
            expected_sha256: None,
            extension: Some("sh".into()),
        },
        payload: json!({}),
        workspace_root: ws,
        allow_workspace_write: false,
        network: WorkflowNetworkMode::LoopbackOnly,
        extra_access: WorkflowExtraAccess {
            allow_local_ports: vec![3000],
            filesystem: vec![grant.unwrap().unwrap()],
        },
        timeout: Duration::from_secs(5),
        limits: WorkflowResourceLimits::default(),
        launcher_bin: None,
        env_overrides: Vec::new(),
    };
    let staged = verify_and_stage_workflow(&req.script, &req.payload).unwrap();
    let scratch = SandboxTempDir::create().unwrap();
    let policy = build_workflow_sandbox_policy(&req, &staged, &scratch).unwrap();
    assert!(policy.read_paths.contains(&base.join("data")));
    assert!(!policy.write_paths.contains(&base.join("data")));
    assert_eq!(policy.scratch_paths, [scratch.path()]);
    let ports = NetworkPolicy::LoopbackOnly {
        allow_local_ports: vec![3000],
    };
    assert_eq!(policy.network, ports);
    req.extra_access.allow_local_ports = vec![0];
    assert!(build_workflow_sandbox_policy(&req, &staged, &scratch).is_err());
}

#[tokio::test]
async fn a_secret_split_between_two_reads_of_a_pipe_is_redacted() {
    use tokio::io::AsyncWriteExt;

    const LIVE: &str = "live-split-Zt93kQ";
    const OVERRIDE: &str = "override-split-81Lm";
    const TOKEN: &str = "ghp_0123456789abcdefghijABCDEFGHIJ";
    let _live = goat2_secret_redaction::live::register_live_secret(LIVE).unwrap();
    let overrides = [
        ("DEPLOY_TOKEN".to_owned(), OVERRIDE.to_owned()),
        ("GREETING".to_owned(), "hello-there".to_owned()),
    ];
    let (mut writer, reader) = tokio::io::duplex(64 * 1024);
    let total = Arc::new(AtomicUsize::new(0));
    let reading = tokio::spawn(drain_bounded(
        reader,
        captured_output_redactor(&overrides),
        Arc::clone(&total),
        Arc::new(AtomicBool::new(false)),
        Arc::new(tokio::sync::Notify::new()),
    ));
    let mut sent = 0;
    for round in 0..40 {
        for secret in [LIVE, OVERRIDE, TOKEN] {
            let line = format!("{}é{secret}é hello-there\n", "x".repeat(round * 7));
            let at = line.find(secret).unwrap() + 1 + round % (secret.len() - 1);
            for part in [&line.as_bytes()[..at], &line.as_bytes()[at..]] {
                writer.write_all(part).await.unwrap();
                writer.flush().await.unwrap();
                tokio::task::yield_now().await;
                sent += part.len();
            }
        }
    }
    drop(writer);
    let out = String::from_utf8(reading.await.unwrap()).unwrap();
    for secret in [LIVE, OVERRIDE, TOKEN] {
        assert!(!out.contains(secret), "{secret} leaked");
    }
    assert_eq!(out.matches("[REDACTED]").count(), 120);
    assert_eq!(
        out.matches("hello-there").count(),
        120,
        "only secret names count"
    );
    assert_eq!(
        total.load(Ordering::Acquire),
        sent,
        "the cap counts what was read"
    );
}
