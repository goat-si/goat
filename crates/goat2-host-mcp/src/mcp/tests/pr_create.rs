use super::*;

const CREATE: &str = "pull_request.create";

fn args() -> Value {
    json!({"title":"Ship the change", "clientRequestId":"create-1"})
}

async fn create(svc: &Service, args: Value) -> SurfaceResult {
    svc.call(
        &circuit_breaker::McpCircuitBreaker::default(),
        svc.host.grant("good").unwrap(),
        CREATE,
        args,
    )
    .await
}

fn assert_mismatch(result: SurfaceResult) {
    assert!(
        matches!(&result, SurfaceResult::Error { error }
        if error.code == ErrorCode::InvalidRequest && error.reason == "invalid_request"
        && !error.retryable),
        "{result:?}"
    );
}

fn assert_unknown(result: SurfaceResult) {
    assert!(
        matches!(&result, SurfaceResult::Error { error }
        if error.code == ErrorCode::UnknownOutcome && !error.retryable
        && error.message.contains("pull_request.list") && error.message.contains("search")
        && error.message.contains("repositories")),
        "{result:?}"
    );
}

#[tokio::test]
async fn gated_untrusted_create_checks_shape_and_outside_client_before_keying() {
    assert!(extra_dispatch::is_approval_gated_write_path(CREATE));
    assert!(is_untrusted_output_path(CREATE));
    let host = Arc::new(Fake::default());
    let svc = Service::for_test(host.clone());
    let grant = McpGrant::outside_client(crate::auth::ClientTokenGrant {
        token_id: "outside".into(),
        label: "Full".into(),
        mode: crate::auth::ClientTokenMode::FullAccess,
        scopes: vec![crate::auth::SCOPE_SOURCE_CONTROL_WRITE.to_owned()],
    });
    let refused = svc.call(&Default::default(), grant, CREATE, args()).await;
    assert!(
        matches!(&refused, SurfaceResult::Error { error }
        if error.reason == "thread_credential_required"),
        "{refused:?}"
    );
    for bad in [
        json!({"title":"No key"}),
        json!({"clientRequestId":"create-1"}),
        json!({"title":"T","clientRequestId":"create-1","host":"elsewhere"}),
        json!({"title":"T","clientRequestId":"create-1","remote":"origin"}),
        json!({"title":"T","clientRequestId":"create-1","draft":"false"}),
        json!({"title":"T","clientRequestId":"create-1","link":null}),
    ] {
        let result = create(&svc, bad).await;
        assert!(
            matches!(&result, SurfaceResult::Error { error }
            if error.code == ErrorCode::InvalidRequest),
            "{result:?}"
        );
    }
    assert!(host.routes.lock().unwrap().is_empty());
    assert!(matches!(
        create(&svc, args()).await,
        SurfaceResult::Ok { .. }
    ));
}

#[tokio::test]
async fn in_flight_and_durable_mismatches_are_invalid_and_success_replays() {
    let dir = tempfile::tempdir().unwrap();
    let host = Arc::new(Fake {
        dir: Some(dir.path().to_owned()),
        ..Fake::default()
    });
    let mut changed = args();
    changed["link"] = json!(false);
    let svc = Service::for_test(host.clone());
    let key = keys::key_for("good", CREATE, "create-1");
    let (tx, rx) = watch::channel(None);
    svc.reservations
        .lock()
        .await
        .insert(key.clone(), (args(), rx));
    assert_mismatch(create(&svc, changed.clone()).await);
    drop(tx);
    assert_unknown(create(&svc, args()).await);
    svc.reservations.lock().await.remove(&key);
    assert!(host.routes.lock().unwrap().is_empty());

    let receipt = json!({"linked":false,"linkError":"link failed"});
    *host.create_result.lock().unwrap() = Some(SurfaceResult::ok(receipt.clone()));
    let first = create(&svc, args()).await;
    assert!(matches!(first, SurfaceResult::Ok { value, .. } if value == receipt));
    drop(svc);
    let restarted = Service::for_test(host.clone());
    host.deny_create.store(true, Ordering::SeqCst);
    assert!(
        matches!(create(&restarted, args()).await, SurfaceResult::Error { error }
        if error.reason == "not_allowed")
    );
    host.deny_create.store(false, Ordering::SeqCst);
    assert_mismatch(create(&restarted, changed).await);
    let replay = create(&restarted, args()).await;
    assert!(matches!(replay, SurfaceResult::Ok { value, .. } if value == receipt));
    assert_eq!(*host.routes.lock().unwrap(), [CREATE]);
}

#[tokio::test]
async fn running_receipt_after_crash_requires_search_without_dispatch() {
    let dir = tempfile::tempdir().unwrap();
    let store = keys::KeyStore::open(dir.path(), keys::now_ms()).unwrap();
    let key = keys::key_for("good", CREATE, "create-1");
    assert!(matches!(
        store.reserve(&key, &args(), keys::now_ms()).unwrap(),
        keys::Found::Reserved
    ));
    drop(store);
    let host = Arc::new(Fake {
        dir: Some(dir.path().to_owned()),
        ..Fake::default()
    });
    let svc = Service::for_test(host.clone());
    assert_unknown(create(&svc, args()).await);
    assert_unknown(create(&svc, args()).await);
    assert!(host.routes.lock().unwrap().is_empty());
}

#[tokio::test]
async fn failed_release_leaves_a_running_receipt_and_blocks_redispatch() {
    let dir = tempfile::tempdir().unwrap();
    let host = Arc::new(Fake {
        dir: Some(dir.path().to_owned()),
        ..Fake::default()
    });
    let svc = Service::for_test(host.clone());
    let Keys::Durable(store) = svc.keys() else {
        panic!("expected a durable key store");
    };
    store
        .with_db(|db| {
            db.execute_batch(
                "CREATE TEMP TRIGGER fail_release BEFORE DELETE ON mcp_keys
                 WHEN OLD.state = 'running' BEGIN SELECT RAISE(ABORT, 'release failed'); END;",
            )
        })
        .unwrap();
    *host.create_result.lock().unwrap() = Some(SurfaceResult::err(
        ErrorCode::Timeout,
        "forge_timeout",
        "read failed",
        true,
    ));
    assert!(
        matches!(create(&svc, args()).await, SurfaceResult::Error { error }
        if error.reason == "forge_timeout")
    );
    assert_unknown(create(&svc, args()).await);
    assert_eq!(*host.routes.lock().unwrap(), [CREATE]);
}

#[tokio::test]
async fn approval_and_transient_reads_release_but_ambiguous_writes_never_do() {
    let dir = tempfile::tempdir().unwrap();
    let host = Arc::new(Fake {
        dir: Some(dir.path().to_owned()),
        ..Fake::default()
    });
    let svc = Service::for_test(host.clone());
    *host.create_result.lock().unwrap() = Some(SurfaceResult::NeedsHuman {
        handoff: api::Handoff {
            handoff_id: "approve".into(),
            approval: None,
            kind: "approval".into(),
            title: "Approve".into(),
            state: "open".into(),
            expires_at: None,
            target_path: CREATE.into(),
        },
        next: None,
        cell_abort: None,
    });
    assert!(matches!(
        create(&svc, args()).await,
        SurfaceResult::NeedsHuman { .. }
    ));
    for (code, reason) in [
        (ErrorCode::Unavailable, "forge_unavailable"),
        (ErrorCode::ResourceExhausted, "forge_rate_limited"),
        (ErrorCode::Timeout, "forge_timeout"),
    ] {
        *host.create_result.lock().unwrap() =
            Some(SurfaceResult::err(code, reason, "read failed", true));
        let result = create(&svc, args()).await;
        assert!(
            matches!(&result, SurfaceResult::Error { error } if error.reason == reason && error.retryable),
            "{result:?}"
        );
    }
    // An unknown code takes precedence even over a reason used for a pre-write failure.
    *host.create_result.lock().unwrap() = Some(SurfaceResult::err(
        ErrorCode::UnknownOutcome,
        "forge_timeout",
        "lost reply",
        false,
    ));
    assert_unknown(create(&svc, args()).await);
    drop(svc);
    assert_unknown(create(&Service::for_test(host.clone()), args()).await);
    assert_eq!(*host.routes.lock().unwrap(), [CREATE; 5]);
}
