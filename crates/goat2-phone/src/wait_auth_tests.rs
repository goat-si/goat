//! `wait_auth` handoffs through [`Goat2PhoneAdapter`] on in-process and sidecar devices: input is
//! refused while a handoff is open, only the host's one-time token resumes it, and a withdrawn
//! handoff frees the device without making its token usable.

use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixListener;

use crate::{
    BatchActionRequest, CommandTarget, CommandVerdict, Goat2PhoneAdapter, PhoneCommand,
    WaitAuthIssue,
};

const DEVICE: &str = "ios-auth-01";

fn home() -> PhoneCommand {
    PhoneCommand::Button {
        button: "home".to_owned(),
    }
}

struct FakeDaemon {
    seen: Arc<Mutex<Vec<String>>>,
    _dir: tempfile::TempDir,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for FakeDaemon {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// A sidecar that confirms every act and batch; with `drop_release` a HID release gets no reply.
fn spawn_daemon(drop_release: bool) -> (FakeDaemon, std::path::PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let sock = dir.path().join("agent-iphone.sock");
    let listener = UnixListener::bind(&sock).unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let seen_t = Arc::clone(&seen);
    let task = tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let (read_half, mut write_half) = stream.into_split();
            let mut reader = BufReader::new(read_half);
            let mut line = String::new();
            if reader.read_line(&mut line).await.unwrap_or(0) == 0 {
                continue;
            }
            let req: Value = serde_json::from_str(&line).unwrap();
            let method = req["method"].as_str().unwrap_or("").to_owned();
            let kind = req["params"]["command"]["type"]
                .as_str()
                .unwrap_or("")
                .to_owned();
            seen_t.lock().unwrap().push(format!("{method}:{kind}"));
            if drop_release && kind == "release_hid" {
                continue;
            }
            let detail = if method == "observe" {
                json!({
                    "method": "phone.observe",
                    "deviceId": DEVICE,
                    "foregroundBundle": "com.example.app",
                    "locked": false,
                    "secureScreenDetected": false,
                    "elements": [],
                })
            } else {
                json!({ "method": method })
            };
            let resp = json!({ "id": req["id"], "ok": true, "result": {
                "verdict": "confirmed", "effect": "done", "snapshotId": null,
                "errorCode": null, "nothingSent": false, "detail": detail,
            }});
            let mut out = serde_json::to_vec(&resp).unwrap();
            out.push(b'\n');
            let _ = write_half.write_all(&out).await;
            let _ = write_half.flush().await;
        }
    });
    (
        FakeDaemon {
            seen,
            _dir: dir,
            task,
        },
        sock,
    )
}

fn sent(daemon: &FakeDaemon) -> Vec<String> {
    daemon.seen.lock().unwrap().clone()
}

async fn resume(
    adapter: &Goat2PhoneAdapter,
    device: &str,
    issue: &WaitAuthIssue,
) -> CommandVerdict {
    adapter
        .resume_wait_auth(
            device,
            issue.host_resume_token.as_str(),
            &issue.challenge.intent_digest,
        )
        .await
        .verdict
}

#[tokio::test]
async fn local_handoff_blocks_input_until_its_token_resumes_it() {
    let (adapter, _driver) = Goat2PhoneAdapter::with_mock_default();
    let device = adapter.list_devices().await[0].device_id.clone();
    let lease = adapter.claim_control(&device, "agent").await.unwrap();
    let target = CommandTarget::with_epoch(&device, lease.control_epoch);

    let issue = adapter
        .begin_wait_auth_for(target.clone(), "Unlock with Face ID", 30_000)
        .await
        .expect("handoff opens");
    let blocked = adapter.act(target.clone(), home()).await;
    assert_eq!(blocked.error_code.as_deref(), Some("wait_auth_pending"));
    assert!(blocked.nothing_sent);
    let again = adapter
        .begin_wait_auth_for(target.clone(), "again", 30_000)
        .await
        .expect_err("one handoff at a time");
    assert_eq!(again.error_code.as_deref(), Some("wait_auth_pending"));

    let wrong = adapter
        .resume_wait_auth(&device, "wrt_guess", &issue.challenge.intent_digest)
        .await;
    assert_eq!(wrong.verdict, CommandVerdict::Refused);
    assert_eq!(
        resume(&adapter, &device, &issue).await,
        CommandVerdict::Confirmed
    );
    assert_eq!(
        adapter.act(target, home()).await.verdict,
        CommandVerdict::Confirmed
    );
}

#[tokio::test]
async fn local_withdrawn_handoff_frees_input_and_its_token_is_dead() {
    let (adapter, _driver) = Goat2PhoneAdapter::with_mock_default();
    let device = adapter.list_devices().await[0].device_id.clone();
    let lease = adapter.claim_control(&device, "agent").await.unwrap();
    let target = CommandTarget::with_epoch(&device, lease.control_epoch);

    let issue = adapter
        .begin_wait_auth_for(target.clone(), "Enter passcode", 30_000)
        .await
        .unwrap();
    assert!(!adapter.withdraw_wait_auth(&device, "wa_other").await);
    assert!(
        adapter
            .withdraw_wait_auth(&device, &issue.challenge.challenge_id)
            .await
    );
    assert!(adapter.pending_wait_auth(&device).await.unwrap().is_none());
    assert_eq!(
        adapter.act(target, home()).await.verdict,
        CommandVerdict::Confirmed
    );
    assert_eq!(
        resume(&adapter, &device, &issue).await,
        CommandVerdict::Refused
    );
}

#[tokio::test]
async fn sidecar_handoff_releases_hid_and_refuses_input_before_the_daemon() {
    let (daemon, sock) = spawn_daemon(false);
    let adapter = Goat2PhoneAdapter::with_sidecar_socket(&sock);
    let target = CommandTarget::with_epoch(DEVICE, 3);

    let issue = adapter
        .begin_wait_auth_for(target.clone(), "Unlock the phone", 30_000)
        .await
        .expect("handoff opens");
    assert_eq!(sent(&daemon), vec!["act:release_hid"]);
    assert_eq!(
        adapter
            .pending_wait_auth(DEVICE)
            .await
            .unwrap()
            .map(|c| c.challenge_id),
        Some(issue.challenge.challenge_id.clone())
    );

    let blocked = adapter.act(target.clone(), home()).await;
    assert_eq!(blocked.error_code.as_deref(), Some("wait_auth_pending"));
    let batch = adapter
        .act_batch(target.clone(), BatchActionRequest::new(vec![home()]))
        .await;
    assert_eq!(
        batch.receipts[0].error_code.as_deref(),
        Some("wait_auth_pending")
    );
    // A release stays allowed: it hands the phone to the person, it is not input.
    assert_eq!(
        adapter
            .act(target.clone(), PhoneCommand::ReleaseHid)
            .await
            .verdict,
        CommandVerdict::Confirmed
    );
    assert_eq!(sent(&daemon), vec!["act:release_hid", "act:release_hid"]);

    assert_eq!(
        resume(&adapter, DEVICE, &issue).await,
        CommandVerdict::Confirmed
    );
    assert_eq!(
        resume(&adapter, DEVICE, &issue).await,
        CommandVerdict::Refused
    );
    assert_eq!(
        adapter.act(target, home()).await.verdict,
        CommandVerdict::Confirmed
    );
    assert_eq!(sent(&daemon).last().map(String::as_str), Some("act:button"));
}

#[tokio::test]
async fn a_local_handoff_whose_host_never_came_back_expires_on_its_own() {
    let (adapter, _driver) = Goat2PhoneAdapter::with_mock_default();
    let device = adapter.list_devices().await[0].device_id.clone();
    let lease = adapter.claim_control(&device, "agent").await.unwrap();
    let target = CommandTarget::with_epoch(&device, lease.control_epoch);
    // Opened and then abandoned (a cancelled call dropped its token) with a 1 ms lifetime.
    let _lost = adapter.open_wait_auth(&device, "Unlock", 1).await.unwrap();
    // discipline-allow: test-fixed-sleep outlives a 1 ms challenge; no child process involved
    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    assert!(adapter.pending_wait_auth(&device).await.unwrap().is_none());
    assert_eq!(
        adapter.act(target.clone(), home()).await.verdict,
        CommandVerdict::Confirmed
    );
    adapter
        .begin_wait_auth_for(target, "again", 30_000)
        .await
        .expect("a new handoff opens");
}

#[tokio::test]
async fn an_open_handoff_still_lets_a_touch_lift() {
    let (adapter, _driver) = Goat2PhoneAdapter::with_mock_default();
    let device = adapter.list_devices().await[0].device_id.clone();
    let lease = adapter.claim_control(&device, "agent").await.unwrap();
    let target = CommandTarget::with_epoch(&device, lease.control_epoch);
    adapter
        .begin_wait_auth_for(target, "Unlock", 30_000)
        .await
        .unwrap();
    let begin = adapter
        .send_live_input(
            &device,
            lease.control_epoch,
            crate::LiveInputEvent::TouchBegin {
                contact_id: 0,
                x: 5.0,
                y: 5.0,
                edge: crate::DigitizerEdge::None,
            },
        )
        .await;
    assert!(begin.is_err(), "a new touch is refused during a handoff");
    let lift = adapter
        .send_live_input(
            &device,
            lease.control_epoch,
            crate::LiveInputEvent::TouchCancel { contact_id: 0 },
        )
        .await;
    assert!(
        !matches!(&lift, Err(crate::PhoneError::ControlLocked(reason)) if reason.contains("authentication")),
        "lifting a touch is not refused by the handoff: {lift:?}"
    );
}

#[tokio::test]
async fn sidecar_handoff_whose_release_is_lost_is_withdrawn_and_taints() {
    let (daemon, sock) = spawn_daemon(true);
    let adapter = Goat2PhoneAdapter::with_sidecar_socket(&sock);
    let target = CommandTarget::with_epoch(DEVICE, 3);

    let failed = adapter
        .begin_wait_auth_for(target.clone(), "Unlock the phone", 30_000)
        .await
        .expect_err("a lost release opens no handoff");
    assert_eq!(failed.verdict, CommandVerdict::Unverifiable);
    assert!(adapter.pending_wait_auth(DEVICE).await.unwrap().is_none());
    assert_eq!(sent(&daemon), vec!["act:release_hid"]);
    let after = adapter.act(target, home()).await;
    assert_eq!(after.error_code.as_deref(), Some("tainted_session"));
}
