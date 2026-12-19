//! Fail-first adversarial security tests for `ssh.host_prepare` write-policy enforcement (#6413).

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use crate::ssh::host_prepare::{SshExecOutput, SshTransport, SshTransportError};
use goat2_contracts::{ClientFrame, RequestId, RequestOutcome, RuntimeMode, ThreadId, ThreadKind};
use serde_json::json;

use super::test_support::{make_host, start_thread_with_mode};
use super::{authorize_extra_write, handle_host};
use crate::api::{ErrorCode, SurfaceResult, WsHost};
use crate::core::Host;

struct CountingReadyTransport {
    calls: Arc<AtomicUsize>,
}

#[async_trait::async_trait]
impl SshTransport for CountingReadyTransport {
    async fn exec(
        &self,
        _host: &str,
        remote_cmd: &str,
        _timeout: Duration,
    ) -> Result<SshExecOutput, SshTransportError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        if remote_cmd.contains("uname -s") {
            return Ok(SshExecOutput {
                exit_code: 0,
                stdout: [
                    "OS=Linux",
                    "ARCH=x86_64",
                    "BIN=/home/ubuntu/.local/bin/goat2-host",
                    "VERSION=0.2.0",
                    "HEALTHY=yes",
                    "WRITABLE=yes",
                ]
                .join("\n"),
                stderr: String::new(),
            });
        }
        Ok(SshExecOutput {
            exit_code: 0,
            stdout: "PROVIDER\tcodex\t1\t/usr/local/bin/codex\t1\t0.167.2\n".into(),
            stderr: String::new(),
        })
    }

    async fn upload_file(
        &self,
        _host: &str,
        _local_path: &Path,
        _remote_path: &str,
        _timeout: Duration,
    ) -> Result<(), SshTransportError> {
        Ok(())
    }
}

async fn resolve_approval(
    host: &Host,
    thread_id: &ThreadId,
    request_id: &str,
    outcome: RequestOutcome,
) {
    host.command(ClientFrame::ResolveRequest {
        machine: None,
        req_id: format!("res-{request_id}"),
        client_request_id: format!("res-{request_id}"),
        thread_id: thread_id.clone(),
        request_id: RequestId::new(request_id),
        outcome,
        text: None,
        answers: None,
        option_id: None,
    })
    .await
    .expect("resolve approval request");
}

fn needs_human_id(res: SurfaceResult) -> String {
    match res {
        SurfaceResult::NeedsHuman { handoff, .. } => {
            assert_eq!(handoff.target_path, "ssh.host_prepare");
            assert!(
                handoff.handoff_id.starts_with("grant_"),
                "expected grant_* handoff id, got {}",
                handoff.handoff_id
            );
            handoff.handoff_id
        }
        other => panic!("expected NeedsHuman for ssh.host_prepare, got {other:?}"),
    }
}

#[tokio::test]
async fn ssh_host_prepare_enforces_write_policy_and_isolates_hosts_and_payloads() {
    let (host, codex, dir) = make_host().await;
    let calls = Arc::new(AtomicUsize::new(0));
    host.set_ssh_transport(Arc::new(CountingReadyTransport {
        calls: Arc::clone(&calls),
    }));
    let cwd = dir.path().display().to_string();

    let (tid, caller) = start_thread_with_mode(
        &host,
        &codex,
        "ssh-prep-approval-required",
        &cwd,
        RuntimeMode::ApprovalRequired,
    )
    .await;

    let args_a = json!({
        "host": "box-a",
        "port": 3773,
        "clientRequestId": "ssh-prep-a"
    });
    let args_b = json!({
        "host": "box-b",
        "port": 3773,
        "clientRequestId": "ssh-prep-b"
    });
    let args_a_tampered = json!({
        "host": "box-a",
        "port": 3773,
        "forceUpgrade": true,
        "clientRequestId": "ssh-prep-a-upgrade"
    });

    // 1. Pre-key gate MUST enforce write policy (must NOT fall through `_ => Ok(())`).
    let pre_err = authorize_extra_write(&host, &caller, "ssh.host_prepare", &args_a)
        .await
        .expect_err("authorize_extra_write must gate ssh.host_prepare in ApprovalRequired");
    let req_a = needs_human_id(pre_err);
    assert_eq!(calls.load(Ordering::SeqCst), 0);

    // 2. Direct handler dispatch MUST ALSO refuse without approval (no SSH transport execution).
    let direct = handle_host(&host, &caller, "ssh.host_prepare", args_a.clone())
        .await
        .expect("ssh.host_prepare is dispatched");
    assert_eq!(needs_human_id(direct), req_a);
    assert_eq!(
        calls.load(Ordering::SeqCst),
        0,
        "SSH transport must never execute before person approval"
    );

    // 3. Approving box-a allows box-a with the exact same payload...
    resolve_approval(&host, &tid, &req_a, RequestOutcome::Accept).await;
    authorize_extra_write(&host, &caller, "ssh.host_prepare", &args_a)
        .await
        .expect("approved box-a must pass authorize_extra_write");
    let ok = handle_host(&host, &caller, "ssh.host_prepare", args_a.clone())
        .await
        .expect("ssh.host_prepare is dispatched");
    assert!(
        matches!(ok, SurfaceResult::Ok { .. }),
        "approved box-a must execute: {ok:?}"
    );
    let calls_after_a = calls.load(Ordering::SeqCst);
    assert!(calls_after_a > 0);

    // 4. ...but MUST NOT pre-approve box-b...
    let req_b = needs_human_id(
        authorize_extra_write(&host, &caller, "ssh.host_prepare", &args_b)
            .await
            .expect_err("approving box-a must never pre-approve box-b"),
    );
    assert_ne!(req_a, req_b);
    let direct_b = handle_host(&host, &caller, "ssh.host_prepare", args_b)
        .await
        .expect("ssh.host_prepare is dispatched");
    assert_eq!(needs_human_id(direct_b), req_b);
    assert_eq!(calls.load(Ordering::SeqCst), calls_after_a);

    // 5. ...and MUST NOT pre-approve box-a with altered payload flags!
    let req_tampered = needs_human_id(
        authorize_extra_write(&host, &caller, "ssh.host_prepare", &args_a_tampered)
            .await
            .expect_err("approving box-a must never pre-approve altered payload"),
    );
    assert_ne!(req_a, req_tampered);
    assert_ne!(req_b, req_tampered);
    assert_eq!(calls.load(Ordering::SeqCst), calls_after_a);

    // 6. Declining box-b refuses it with PermissionDenied (capability_denied).
    resolve_approval(&host, &tid, &req_b, RequestOutcome::Decline).await;
    let declined = authorize_extra_write(
        &host,
        &caller,
        "ssh.host_prepare",
        &json!({
            "host": "box-b",
            "port": 3773,
            "clientRequestId": "ssh-prep-b"
        }),
    )
    .await
    .expect_err("declined box-b must be refused");
    assert!(
        matches!(
            declined,
            SurfaceResult::Error { ref error }
                if error.code == ErrorCode::PermissionDenied && error.reason == "capability_denied"
        ),
        "expected PermissionDenied/capability_denied, got {declined:?}"
    );
}

#[tokio::test]
async fn ssh_host_prepare_invalid_or_worker_callers_never_open_approval_and_full_access_works() {
    let (host, codex, dir) = make_host().await;
    let calls = Arc::new(AtomicUsize::new(0));
    host.set_ssh_transport(Arc::new(CountingReadyTransport {
        calls: Arc::clone(&calls),
    }));
    let cwd = dir.path().display().to_string();

    let (tid, caller) = start_thread_with_mode(
        &host,
        &codex,
        "ssh-prep-precheck",
        &cwd,
        RuntimeMode::ApprovalRequired,
    )
    .await;

    // Invalid host alias fails closed before opening any approval card.
    let bad = authorize_extra_write(
        &host,
        &caller,
        "ssh.host_prepare",
        &json!({ "host": "evil;rm -rf /", "clientRequestId": "bad-1" }),
    )
    .await
    .expect_err("invalid host must fail precheck");
    assert!(matches!(bad, SurfaceResult::Error { .. }), "{bad:?}");

    // Worker caller fails closed before opening any approval card.
    let mut worker = caller.clone();
    worker.kind = ThreadKind::Worker;
    let denied = authorize_extra_write(
        &host,
        &worker,
        "ssh.host_prepare",
        &json!({ "host": "box-a", "clientRequestId": "worker-1" }),
    )
    .await
    .expect_err("worker must fail precheck");
    assert!(
        matches!(
            denied,
            SurfaceResult::Error { ref error } if error.code == ErrorCode::PermissionDenied
        ),
        "{denied:?}"
    );

    let opened_grants = host
        .store()
        .read_after(&tid, 0)
        .unwrap()
        .into_iter()
        .filter(|l| {
            matches!(
                &l.event,
                goat2_contracts::LogEvent::RequestOpened(r)
                    if r.request_id.as_str().starts_with("grant_")
            )
        })
        .count();
    assert_eq!(
        opened_grants, 0,
        "invalid args or worker caller must never open approval cards"
    );

    // Full-access default remains preserved on a fresh run.
    let (_full_tid, full_caller) = start_thread_with_mode(
        &host,
        &codex,
        "ssh-prep-full-access",
        &cwd,
        RuntimeMode::FullAccess,
    )
    .await;
    let full_args = json!({
        "host": "box-full",
        "port": 3773,
        "clientRequestId": "ssh-prep-full"
    });
    authorize_extra_write(&host, &full_caller, "ssh.host_prepare", &full_args)
        .await
        .expect("full-access authorize_extra_write succeeds");
    let ok = handle_host(&host, &full_caller, "ssh.host_prepare", full_args)
        .await
        .expect("ssh.host_prepare is dispatched");
    assert!(matches!(ok, SurfaceResult::Ok { .. }), "{ok:?}");
    assert!(calls.load(Ordering::SeqCst) > 0);
}
