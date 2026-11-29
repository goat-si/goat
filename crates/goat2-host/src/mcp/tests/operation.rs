//! Operation contracts exercised through the dispatcher, HTTP, and the durable store.
#![cfg(not(windows))]
use super::*;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use hmac::{Hmac, Mac};
use sha2::Sha256;
use std::sync::OnceLock;

fn producer_entry() -> &'static Value {
    static ENTRY: OnceLock<Value> = OnceLock::new();
    ENTRY.get_or_init(|| {
        let mut e = entry("thread.start").unwrap().clone();
        e["operation"] = json!("project_clone");
        e
    })
}
async fn serve_producer(dir: Option<std::path::PathBuf>) -> (String, Arc<Fake>) {
    let host = Arc::new(Fake {
        dir,
        ..Fake::default()
    });
    let service = Service {
        host: host.clone(),
        reservations: Arc::new(Mutex::new(HashMap::new())),
        own_keys: keys::open_handle(host.data_dir()).0,
        operations: operations::OperationRegistry::new(host.data_dir()),
        producer_entry: Some(producer_entry()),
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(axum::serve(listener, router_with_service(host.clone(), service)).into_future());
    (format!("http://{addr}/mcp"), host)
}
async fn invoke(url: &str, caller: &str, path: &str, args: Value) -> Value {
    call(url, caller, "goat_call", json!({"path":path,"args":args})).await
}
fn token(result: &Value) -> &str {
    result["meta"]["operation"]["operationId"].as_str().unwrap()
}
fn resign(dir: &std::path::Path, original: &str, change: impl FnOnce(&mut Value)) -> String {
    let parts: Vec<_> = original.split('.').collect();
    let mut body: Value =
        serde_json::from_slice(&URL_SAFE_NO_PAD.decode(parts[1]).unwrap()).unwrap();
    change(&mut body);
    let body = URL_SAFE_NO_PAD.encode(serde_json::to_vec(&body).unwrap());
    let secret = std::fs::read(dir.join("mcp-keys/agent-surface-operation-key")).unwrap();
    let mut mac = Hmac::<Sha256>::new_from_slice(&secret).unwrap();
    mac.update(body.as_bytes());
    format!(
        "op1.{body}.{}",
        URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes())
    )
}

#[tokio::test]
async fn producer_http_replay_and_success_failure() {
    let dir = tempfile::tempdir().unwrap();
    let (url, host) = serve_producer(Some(dir.path().into())).await;
    let described = call(
        &url,
        "good",
        "goat_describe",
        json!({"paths":["operation.read", "operation.wait", "operation.cancel"]}),
    )
    .await;
    assert_eq!(described["value"]["entries"].as_array().unwrap().len(), 3);
    assert_eq!(described["value"]["missing"], json!([]));
    let args = json!({"task":"parallel","clientRequestId":"same"});
    let first = invoke(&url, "good", "thread.start", args.clone()).await;
    assert_eq!(first["value"]["accepted"], true);
    assert_eq!(first["meta"]["operation"]["kind"], "project_clone");
    let replay = invoke(&url, "good", "thread.start", args).await;
    assert_eq!(first, replay);
    let op = token(&first);
    let observed = invoke(&url, "good", "operation.read", json!({"operationId":op})).await;
    assert!(matches!(
        observed["value"]["operation"]["state"].as_str(),
        Some("queued" | "running" | "succeeded")
    ));
    let done = invoke(
        &url,
        "good",
        "operation.wait",
        json!({"operationId":op,"timeoutMs":1000}),
    )
    .await;
    assert_eq!(done["value"]["operation"]["state"], "succeeded");
    assert_eq!(done["value"]["result"]["value"]["task"], "parallel");
    assert_eq!(host.calls.load(Ordering::SeqCst), 1);
    let failure = invoke(&url, "good", "thread.start", json!({"task":"refused"})).await;
    let done = invoke(
        &url,
        "good",
        "operation.wait",
        json!({"operationId":token(&failure),"timeoutMs":1000}),
    )
    .await;
    assert_eq!(done["value"]["operation"]["state"], "failed");
    assert_eq!(done["value"]["result"]["error"]["reason"], "not_empty");
    let (restarted, _) = serve_producer(Some(dir.path().into())).await;
    let replay = invoke(
        &restarted,
        "good",
        "thread.start",
        json!({"task":"parallel","clientRequestId":"same"}),
    )
    .await;
    assert_eq!(replay, first);
    let lost = invoke(
        &restarted,
        "good",
        "operation.read",
        json!({"operationId":op}),
    )
    .await;
    assert_eq!(lost["value"]["operation"]["state"], "unknown");
    let lost_wait = invoke(
        &restarted,
        "good",
        "operation.wait",
        json!({"operationId":op,"timeoutMs":1000}),
    )
    .await;
    assert_eq!(lost_wait["value"]["operation"]["state"], "unknown");
    assert!(lost_wait["value"].get("timedOut").is_none());
}

#[tokio::test]
async fn signature_identity_expiry_and_missing_are_distinct() {
    let dir = tempfile::tempdir().unwrap();
    let (url, _) = serve_producer(Some(dir.path().into())).await;
    let started = invoke(&url, "good", "thread.start", json!({"task":"one"})).await;
    let op = token(&started);
    for bad in [
        "op1.!.!".to_owned(),
        "not-a-token".to_owned(),
        format!("{op}x"),
        resign(dir.path(), op, |p| p["k"] = json!("invalid")),
        resign(dir.path(), op, |p| p["e"] = json!("wrong")),
        resign(dir.path(), op, |p| p["k"] = json!("worktree_cleanup")),
    ] {
        let got = invoke(&url, "good", "operation.read", json!({"operationId":bad})).await;
        assert_eq!(got["error"]["reason"], "not_found", "{got}");
    }
    assert_eq!(
        invoke(&url, "worker", "operation.read", json!({"operationId":op})).await["error"]["reason"],
        "not_found"
    );
    assert_eq!(
        invoke(
            &url,
            "worker",
            "operation.cancel",
            json!({"operationId":op,"clientRequestId":"c"})
        )
        .await["error"]["reason"],
        "not_found"
    );
    let old = resign(dir.path(), op, |p| {
        p["t"] = json!(keys::now_ms() - keys::KEY_LIFETIME_MS - 1);
        p["n"] = json!(uuid::Uuid::new_v4().to_string());
    });
    assert_eq!(
        invoke(&url, "good", "operation.read", json!({"operationId":old})).await["error"]["reason"],
        "expired"
    );
    let missing = resign(dir.path(), op, |p| {
        p["n"] = json!(uuid::Uuid::new_v4().to_string())
    });
    assert_eq!(
        invoke(
            &url,
            "good",
            "operation.read",
            json!({"operationId":missing})
        )
        .await["value"]["operation"]["state"],
        "unknown"
    );
    for args in [
        json!({"operationId":""}),
        json!({"operationId":"a".repeat(4097)}),
        json!({"operationId":op,"extra":1}),
    ] {
        assert_eq!(
            invoke(&url, "good", "operation.read", args).await["error"]["reason"],
            "invalid_params"
        );
    }
    for n in [0, 300001] {
        assert_eq!(
            invoke(
                &url,
                "good",
                "operation.wait",
                json!({"operationId":op,"timeoutMs":n})
            )
            .await["error"]["reason"],
            "invalid_params"
        );
    }
}

#[tokio::test]
async fn timeout_does_not_cancel_and_cancel_domain_is_scoped() {
    let dir = tempfile::tempdir().unwrap();
    let (url, host) = serve_producer(Some(dir.path().into())).await;
    let first = invoke(&url, "good", "thread.start", json!({"task":"blocked"})).await;
    let op = token(&first);
    let waited = invoke(
        &url,
        "good",
        "operation.wait",
        json!({"operationId":op,"timeoutMs":1}),
    )
    .await;
    assert_eq!(waited["value"]["timedOut"], true);
    assert!(matches!(
        waited["value"]["operation"]["state"].as_str(),
        Some("queued" | "running")
    ));
    assert_eq!(
        invoke(
            &url,
            "good",
            "operation.cancel",
            json!({"operationId":op,"clientRequestId":"shared"})
        )
        .await["error"]["reason"],
        "not_cancellable"
    );
    host.gate.notify_one();
    let done = invoke(
        &url,
        "good",
        "operation.wait",
        json!({"operationId":op,"timeoutMs":1000}),
    )
    .await;
    assert_eq!(done["value"]["operation"]["state"], "succeeded");
    assert_eq!(
        invoke(
            &url,
            "good",
            "operation.cancel",
            json!({"operationId":op,"clientRequestId":"shared"})
        )
        .await["error"]["reason"],
        "not_cancellable"
    );
    let other = invoke(&url, "good", "thread.start", json!({"task":"two"})).await;
    assert_eq!(
        invoke(
            &url,
            "good",
            "operation.cancel",
            json!({"operationId":token(&other),"clientRequestId":"shared"})
        )
        .await["error"]["reason"],
        "idempotency_mismatch"
    );
    let worker = invoke(&url, "worker", "thread.start", json!({"task":"two"})).await;
    assert_eq!(
        invoke(
            &url,
            "worker",
            "operation.cancel",
            json!({"operationId":token(&worker),"clientRequestId":"shared"})
        )
        .await["error"]["reason"],
        "not_cancellable"
    );
    let finished_worker = invoke(
        &url,
        "worker",
        "operation.wait",
        json!({"operationId":token(&worker),"timeoutMs":1000}),
    )
    .await;
    assert_eq!(finished_worker["value"]["operation"]["state"], "succeeded");
    assert_eq!(host.calls.load(Ordering::SeqCst), 3);
    let (restarted, _) = serve_producer(Some(dir.path().into())).await;
    assert_eq!(
        invoke(
            &restarted,
            "good",
            "operation.read",
            json!({"operationId":op})
        )
        .await["value"]["operation"]["state"],
        "unknown"
    );
    assert_eq!(
        invoke(
            &restarted,
            "good",
            "operation.cancel",
            json!({"operationId":op,"clientRequestId":"shared"})
        )
        .await["error"]["reason"],
        "not_cancellable"
    );
    assert_eq!(
        invoke(
            &restarted,
            "good",
            "operation.cancel",
            json!({"operationId":token(&other),"clientRequestId":"shared"})
        )
        .await["error"]["reason"],
        "idempotency_mismatch"
    );
    assert_eq!(
        invoke(&url, "good", "operation.cancel", json!({"operationId":op})).await["error"]["reason"],
        "invalid_params"
    );
}

#[tokio::test]
async fn non_durable_refuses_producer_and_cancel_before_work() {
    let (url, host) = serve_producer(None).await;
    let r = invoke(&url, "good", "thread.start", json!({"task":"one"})).await;
    assert_eq!(r["error"]["reason"], "storage_failed");
    let r = invoke(
        &url,
        "good",
        "thread.start",
        json!({"task":"one","clientRequestId":"k"}),
    )
    .await;
    assert_eq!(r["error"]["reason"], "storage_failed");
    assert_eq!(host.calls.load(Ordering::SeqCst), 0);
    let dir = tempfile::tempdir().unwrap();
    let not_a_dir = dir.path().join("file");
    std::fs::write(&not_a_dir, b"x").unwrap();
    let (unavailable, unavailable_host) = serve_producer(Some(not_a_dir)).await;
    assert_eq!(
        invoke(&unavailable, "good", "thread.start", json!({"task":"one"})).await["error"]["reason"],
        "storage_failed"
    );
    assert_eq!(unavailable_host.calls.load(Ordering::SeqCst), 0);
    let (durable, _) = serve_producer(Some(dir.path().into())).await;
    let started = invoke(&durable, "good", "thread.start", json!({"task":"one"})).await;
    // Same signing environment, but the cancel admission backend has become unavailable.
    let registry = operations::OperationRegistry::new(Some(dir.path().into()));
    let result = registry
        .cancel(
            &keys::Keys::Memory,
            "good",
            &operations::CancelArgs {
                operation_id: token(&started).into(),
                client_request_id: "k".into(),
            },
        )
        .await;
    assert!(matches!(result,SurfaceResult::Error{error} if error.reason=="storage_failed"));
}

#[tokio::test]
async fn canonical_environment_and_private_key_are_enforced() {
    use std::os::unix::fs::PermissionsExt;
    let first_dir = tempfile::tempdir().unwrap();
    let second_dir = tempfile::tempdir().unwrap();
    let (first, _) = serve_producer(Some(first_dir.path().into())).await;
    let started = invoke(&first, "good", "thread.start", json!({"task":"one"})).await;
    let key = first_dir
        .path()
        .join("mcp-keys/agent-surface-operation-key");
    assert_eq!(
        std::fs::metadata(&key).unwrap().permissions().mode() & 0o777,
        0o600
    );
    // Copy the key deliberately: this isolates the environment digest from HMAC verification.
    let (second, _) = serve_producer(Some(second_dir.path().into())).await;
    std::fs::copy(
        &key,
        second_dir
            .path()
            .join("mcp-keys/agent-surface-operation-key"),
    )
    .unwrap();
    let r = invoke(
        &second,
        "good",
        "operation.read",
        json!({"operationId":token(&started)}),
    )
    .await;
    assert_eq!(r["error"]["reason"], "not_found");
}

#[test]
fn cancel_domain_prunes_only_expired_terminal_rows() {
    let dir = tempfile::tempdir().unwrap();
    let store = keys::KeyStore::open(dir.path(), 0).unwrap();
    store
        .with_db(|db| {
            for state in ["completed", "pending", "approved", "executing", "unknown"] {
                db.execute(
                    "INSERT INTO operation_cancel VALUES (?1, 'digest', ?1, 'boot', 1)",
                    [state],
                )?;
            }
            Ok(())
        })
        .unwrap();
    assert_eq!(store.prune(2).unwrap(), 1);
    let left: Vec<String> = store
        .with_db(|db| {
            let mut stmt = db.prepare("SELECT state FROM operation_cancel ORDER BY state")?;
            stmt.query_map([], |r| r.get(0))?.collect()
        })
        .unwrap();
    assert_eq!(left, ["approved", "executing", "pending", "unknown"]);
}

#[tokio::test]
async fn oversized_result_becomes_unknown_and_does_not_leak() {
    let dir = tempfile::tempdir().unwrap();
    let _store = keys::KeyStore::open(dir.path(), keys::now_ms()).unwrap();
    let registry = operations::OperationRegistry::new(Some(dir.path().into()));
    let accepted = registry
        .start(operations::Kind::WorktreeCleanup, "good", async {
            SurfaceResult::ok(json!("x".repeat(keys::MAX_RESULT_BYTES + 1)))
        })
        .await;
    let accepted = serde_json::to_value(accepted).unwrap();
    let observed = registry.wait("good", token(&accepted), Some(1000)).await;
    let observed = serde_json::to_value(observed).unwrap();
    assert_eq!(observed["value"]["operation"]["state"], "unknown");
    assert!(observed["value"].get("result").is_none());
}

#[tokio::test]
async fn unusable_signing_key_refuses_work_before_dispatch() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let (url, host) = serve_producer(Some(dir.path().into())).await;
    let key = dir.path().join("mcp-keys/agent-surface-operation-key");
    std::fs::write(&key, b"invalid").unwrap();
    std::fs::set_permissions(&key, std::fs::Permissions::from_mode(0o600)).unwrap();
    let result = invoke(&url, "good", "thread.start", json!({"task":"one"})).await;
    assert_eq!(result["error"]["reason"], "storage_failed");
    let keyed = json!({"task":"one","clientRequestId":"key"});
    let result = invoke(&url, "good", "thread.start", keyed.clone()).await;
    assert_eq!(result["error"]["reason"], "storage_failed");
    assert_eq!(host.calls.load(Ordering::SeqCst), 0);
    std::fs::write(&key, [42u8; 32]).unwrap();
    let result = invoke(&url, "good", "thread.start", keyed).await;
    assert_eq!(result["value"]["accepted"], true);
    let done = invoke(
        &url,
        "good",
        "operation.wait",
        json!({"operationId":token(&result),"timeoutMs":1000}),
    )
    .await;
    assert_eq!(done["value"]["operation"]["state"], "succeeded");
    assert_eq!(host.calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn uncertain_dispatch_is_unknown_with_its_bounded_result() {
    let dir = tempfile::tempdir().unwrap();
    let _store = keys::KeyStore::open(dir.path(), keys::now_ms()).unwrap();
    let registry = operations::OperationRegistry::new(Some(dir.path().into()));
    let accepted = registry
        .start(operations::Kind::ProjectClone, "good", async {
            SurfaceResult::err(
                ErrorCode::UnknownOutcome,
                "outcome_unknown",
                "The outcome is uncertain",
                false,
            )
        })
        .await;
    let accepted = serde_json::to_value(accepted).unwrap();
    let observed =
        serde_json::to_value(registry.wait("good", token(&accepted), Some(1000)).await).unwrap();
    assert_eq!(observed["value"]["operation"]["state"], "unknown");
    assert_eq!(
        observed["value"]["result"]["error"]["reason"],
        "outcome_unknown"
    );
    assert!(observed["value"].get("timedOut").is_none());
}
