//! Structured refusals of the sidecar's secret fill: on prepare and act every documented refusal
//! code reaches the receipt as itself, says nothing was sent and leaves the session clean; on commit
//! (the secret was sent) the code is kept but the effect stays unknown and taints. Other RPCs keep
//! the generic mapping.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixListener;

use crate::{
    ActionEffect, CommandTarget, CommandVerdict, FillSecretMode, Goat2PhoneAdapter, PhoneCommand,
    PhoneError, SecretAccessScope, SecretAliasMeta, SecretHandle, SecretProvider, SecretValue,
};

const DEVICE: &str = "ios-refusal-01";
const CANARY: &str = "CANARY-REFUSAL-7731";

struct CountingProvider(Arc<AtomicUsize>);

#[async_trait]
impl SecretProvider for CountingProvider {
    fn provider_id(&self) -> &'static str {
        "counting_test"
    }

    async fn list_aliases(&self) -> Result<Vec<SecretAliasMeta>, PhoneError> {
        Ok(Vec::new())
    }

    async fn resolve(
        &self,
        _handle: &SecretHandle,
        _scope: &SecretAccessScope,
    ) -> Result<SecretValue, PhoneError> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Ok(SecretValue::new(CANARY.to_owned()))
    }
}

/// Where the fake sidecar refuses: phase 1, phase 2, or the plain act RPC.
#[derive(Clone, Copy)]
enum RefuseAt {
    Prepare,
    Commit,
    Act,
}

struct Daemon {
    _dir: tempfile::TempDir,
    sock: std::path::PathBuf,
    seen: Arc<Mutex<Vec<(String, Value)>>>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for Daemon {
    fn drop(&mut self) {
        self.task.abort();
    }
}

fn error(id: &Value, code: &str) -> Value {
    json!({ "id": id, "ok": false, "error": { "code": code, "message": "refused by the fake sidecar" } })
}

fn spawn_daemon(at: RefuseAt, code: &'static str) -> Daemon {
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
            let id = req["id"].clone();
            let method = req["method"].as_str().unwrap_or("").to_owned();
            seen_t
                .lock()
                .unwrap()
                .push((method.clone(), req["params"].clone()));
            let resp = match (method.as_str(), at) {
                ("observe", _) => json!({
                    "id": id,
                    "ok": true,
                    "result": {
                        "verdict": "confirmed",
                        "effect": "done",
                        "snapshotId": "snap_ref_1",
                        "errorCode": null,
                        "nothingSent": false,
                        "detail": {
                            "method": "phone.observe",
                            "deviceId": DEVICE,
                            "foregroundBundle": "com.example.login",
                            "locked": false,
                            "secureScreenDetected": false,
                            "privacyCurtainActive": false,
                            "elements": []
                        }
                    }
                }),
                ("prepare_fill_secret", RefuseAt::Prepare)
                | ("commit_fill_secret", RefuseAt::Commit)
                | ("act", RefuseAt::Act) => error(&id, code),
                ("prepare_fill_secret", _) => json!({
                    "id": id,
                    "ok": true,
                    "result": {
                        "prepared": true,
                        "prepareToken": "prep_tok_ref",
                        "expiresAtMs": 9_999_999_999_u64,
                        "observedSnapshotId": "snap_ref_1",
                        "controlEpoch": 2
                    }
                }),
                _ => json!({
                    "id": id,
                    "ok": true,
                    "result": {
                        "verdict": "confirmed",
                        "effect": "done",
                        "snapshotId": null,
                        "errorCode": null,
                        "nothingSent": false,
                        "detail": {}
                    }
                }),
            };
            let mut bytes = serde_json::to_vec(&resp).unwrap();
            bytes.push(b'\n');
            let _ = write_half.write_all(&bytes).await;
        }
    });
    Daemon {
        _dir: dir,
        sock,
        seen,
        task,
    }
}

fn fill(mode: FillSecretMode, handle: &str) -> PhoneCommand {
    PhoneCommand::FillSecret {
        handle: SecretHandle::new(handle).unwrap(),
        mode,
        snapshot_id: None,
        ref_id: Some("@e2".to_owned()),
    }
}

const HOST_REF: &str = "secret-ref:0123456789abcdef0123456789abcdef";

/// (sidecar code, code the receipt carries)
const PRE_SEND_REFUSALS: &[(&str, &str)] = &[
    ("secure_target_required", "secure_target_required"),
    ("target_not_secure_field", "target_not_secure_field"),
    ("keypad_target_required", "keypad_target_required"),
    ("no_secure_target_detected", "no_secure_target_detected"),
    ("STALE_OBSERVATION", "stale_snapshot"),
    ("stale_observation", "stale_snapshot"),
    ("secret_scope_mismatch", "secret_scope_mismatch"),
];

async fn observed(daemon: &Daemon) -> (Goat2PhoneAdapter, CommandTarget) {
    let adapter = Goat2PhoneAdapter::with_sidecar_socket(&daemon.sock);
    let target = CommandTarget::with_epoch(DEVICE, 2);
    assert_eq!(
        adapter.observe(target.clone()).await.verdict,
        CommandVerdict::Confirmed
    );
    (adapter, target)
}

#[tokio::test]
async fn prepare_refusals_keep_their_code_resolve_nothing_and_leave_the_session_clean() {
    for &(sidecar_code, expected) in PRE_SEND_REFUSALS {
        let daemon = spawn_daemon(RefuseAt::Prepare, sidecar_code);
        let (adapter, target) = observed(&daemon).await;
        let resolves = Arc::new(AtomicUsize::new(0));
        let receipt = adapter
            .act_with_secret_provider(
                target,
                fill(FillSecretMode::Text, HOST_REF),
                Arc::new(CountingProvider(Arc::clone(&resolves))),
            )
            .await;
        assert_eq!(receipt.verdict, CommandVerdict::Refused, "{sidecar_code}");
        assert_eq!(receipt.effect, ActionEffect::NotSent, "{sidecar_code}");
        assert!(receipt.nothing_sent, "{sidecar_code}");
        assert_eq!(
            receipt.error_code.as_deref(),
            Some(expected),
            "{sidecar_code}"
        );
        assert_eq!(resolves.load(Ordering::SeqCst), 0, "{sidecar_code}");
        assert!(
            !adapter.is_tainted(DEVICE).await.unwrap(),
            "{sidecar_code} must not taint the session"
        );
        let seen = daemon.seen.lock().unwrap().clone();
        assert!(
            !seen.iter().any(|(m, _)| m == "commit_fill_secret"),
            "{sidecar_code}: no commit after a refused prepare"
        );
    }
}

#[tokio::test]
async fn commit_errors_keep_their_code_but_stay_unknown_and_taint() {
    for &(sidecar_code, expected) in PRE_SEND_REFUSALS
        .iter()
        .chain([("keyboard_lost", "transport_error")].iter())
    {
        let daemon = spawn_daemon(RefuseAt::Commit, sidecar_code);
        let (adapter, target) = observed(&daemon).await;
        let receipt = adapter
            .act_with_secret_provider(
                target,
                fill(FillSecretMode::Text, HOST_REF),
                Arc::new(CountingProvider(Arc::new(AtomicUsize::new(0)))),
            )
            .await;
        assert_eq!(
            receipt.verdict,
            CommandVerdict::Unverifiable,
            "{sidecar_code}"
        );
        assert_eq!(receipt.effect, ActionEffect::Unknown, "{sidecar_code}");
        assert!(!receipt.nothing_sent, "{sidecar_code}");
        assert_eq!(
            receipt.error_code.as_deref(),
            Some(expected),
            "{sidecar_code}"
        );
        assert!(
            adapter.is_tainted(DEVICE).await.unwrap(),
            "{sidecar_code}: a commit error may have typed"
        );
        assert!(
            !serde_json::to_string(&receipt.detail)
                .unwrap()
                .contains(CANARY)
        );
    }
}

#[tokio::test]
async fn other_mutating_rpcs_keep_the_generic_mapping() {
    for sidecar_code in [
        "STALE_OBSERVATION",
        "secure_target_required",
        "secret_scope_mismatch",
    ] {
        let daemon = spawn_daemon(RefuseAt::Act, sidecar_code);
        let (adapter, target) = observed(&daemon).await;
        let receipt = adapter
            .act(
                target,
                PhoneCommand::Tap {
                    ref_id: "@e2".to_owned(),
                    snapshot_id: None,
                },
            )
            .await;
        assert_eq!(
            receipt.verdict,
            CommandVerdict::Unverifiable,
            "{sidecar_code}"
        );
        assert_eq!(receipt.effect, ActionEffect::Unknown, "{sidecar_code}");
        assert_eq!(
            receipt.error_code.as_deref(),
            Some("transport_error"),
            "{sidecar_code}"
        );
        assert!(adapter.is_tainted(DEVICE).await.unwrap(), "{sidecar_code}");
    }
}

#[tokio::test]
async fn act_refusals_of_a_device_alias_fill_keep_their_code_and_do_not_taint() {
    for &(sidecar_code, expected) in PRE_SEND_REFUSALS {
        let daemon = spawn_daemon(RefuseAt::Act, sidecar_code);
        let (adapter, target) = observed(&daemon).await;
        let receipt = adapter
            .act(target, fill(FillSecretMode::Keypad, "iphone.passcode"))
            .await;
        assert_eq!(receipt.verdict, CommandVerdict::Refused, "{sidecar_code}");
        assert_eq!(receipt.effect, ActionEffect::NotSent, "{sidecar_code}");
        assert!(receipt.nothing_sent, "{sidecar_code}");
        assert_eq!(
            receipt.error_code.as_deref(),
            Some(expected),
            "{sidecar_code}"
        );
        assert!(
            !adapter.is_tainted(DEVICE).await.unwrap(),
            "{sidecar_code} must not taint the session"
        );
    }
}
