use super::*;
use crate::forge::credentials::{
    CredentialMaterial, CredentialMetadata, CredentialSource, CredentialStore, SecretKind,
};
use futures_util::poll;
use tokio::io::AsyncReadExt;

pub(super) fn generation() -> (Arc<Generation>, mpsc::Receiver<Frame>) {
    let (writer, receiver) = mpsc::channel(QUEUE_CAPACITY + 1);
    let (status, _) = watch::channel(Status::Ready);
    let (stop, _) = watch::channel(false);
    (
        Arc::new(Generation {
            owner: Weak::new(),
            pending: Mutex::new(PendingState {
                calls: HashMap::new(),
                late: HashMap::new(),
            }),
            writer,
            frame_slots: Arc::new(Semaphore::new(QUEUE_CAPACITY)),
            frame_bytes: Arc::new(Semaphore::new(QUEUE_BYTES)),
            shutdown_slot: Arc::new(Semaphore::new(1)),
            shutdown_bytes: Arc::new(Semaphore::new(SHUTDOWN_BYTES)),
            status,
            stop,
            reader_done: watch::channel(false).0,
            retired: AtomicBool::new(false),
            closing: AtomicBool::new(false),
            timeout: Duration::from_secs(5),
            restored: Mutex::new(HashSet::new()),
            refusal_sequences: Mutex::new(HashMap::new()),
            snapshot_revisions: Mutex::new(HashMap::new()),
        }),
        receiver,
    )
}
fn metadata() -> CredentialMetadata {
    CredentialMetadata {
        provider: "github".into(),
        origin: "https://github.com".into(),
        account: Some("fixture".into()),
        secret_kind: None,
    }
}
fn scratch() -> tempfile::TempDir {
    let path = crate::forge::test_home().join(".cache/goat2/scratch/forge");
    std::fs::create_dir_all(&path).unwrap();
    tempfile::Builder::new()
        .prefix("writer-")
        .tempdir_in(path)
        .unwrap()
}

/// The Gitea account probe sends the token only on a Forgejo credential for its own origin and
/// accepts only an authenticated Forgejo answer for that exact host.
#[tokio::test]
async fn forgejo_token_account_reads_only_an_authenticated_answer_for_its_host() {
    let status = |auth: &str, host: &str| {
        json!([{"kind":"github","label":"GitHub","status":"missing","version":null,"installHint":"x","detail":null,
            "auth":{"status":"unknown","account":null,"host":null,"detail":null}},
            {"kind":"forgejo","label":"Forgejo / Gitea","status":"available","version":null,"installHint":"x","detail":null,
            "auth":{"status":auth,"account":"alice","host":host,"detail":null}}])
    };
    for (reply, expected) in [
        (status("authenticated", "gitea.local:3000"), Some("alice")),
        (status("authenticated", "other.test"), None),
        (status("unauthenticated", "gitea.local:3000"), None),
    ] {
        let (generation, mut receiver) = generation();
        let backend = Arc::new(HelperBackend::new(HelperConfig {
            program: "unused".into(),
            args: vec![],
            initialize: json!({}),
            timeout: Duration::from_secs(5),
            initialization_timeout: None,
            run_as_node: false,
        }));
        *backend.inner.machine.lock().unwrap() = Machine::Ready(generation.clone());
        let token = SecretValue::new("CANARY-gitea-probe");
        let mut probe = Box::pin(backend.forgejo_token_account("http://gitea.local:3000", &token));
        assert!(poll!(probe.as_mut()).is_pending());
        let frame = receiver.recv().await.unwrap();
        let request: Value = serde_json::from_slice(&frame.bytes).unwrap();
        assert_eq!(request["method"], "forge.providers");
        let credential = &request["params"]["credential"];
        assert_eq!(credential["provider"], "forgejo");
        assert_eq!(credential["origin"], "http://gitea.local:3000");
        assert_eq!(credential["account"], Value::Null);
        assert_eq!(credential["value"], "CANARY-gitea-probe");
        generation
            .pending
            .lock()
            .unwrap()
            .calls
            .get_mut(&frame.id)
            .unwrap()
            .dispatched = true;
        assert!(receive_frame(
            &generation,
            serde_json::to_vec(&json!({"id": frame.id, "result": reply}))
                .unwrap()
                .as_slice()
        ));
        assert_eq!(probe.await.ok().as_deref(), expected);
    }
}

#[tokio::test]
async fn cli_source_and_read_frames_never_carry_token() {
    let (generation, mut receiver) = generation();
    let backend = Arc::new(HelperBackend::new(HelperConfig {
        program: "unused".into(),
        args: vec![],
        initialize: json!({}),
        timeout: Duration::from_secs(5),
        initialization_timeout: None,
        run_as_node: false,
    }));
    *backend.inner.machine.lock().unwrap() = Machine::Ready(generation.clone());
    let source = GitLabCliCredentialSource::new(
        backend.clone(),
        "/repo".into(),
        "https://example.test".into(),
        None,
    );
    let mut lookup = Box::pin(source.snapshot());
    assert!(poll!(lookup.as_mut()).is_pending());
    let frame = receiver.recv().await.unwrap();
    let request: Value = serde_json::from_slice(&frame.bytes).unwrap();
    assert_eq!(request["method"], "credential.gitlab_cli");
    assert!(!String::from_utf8_lossy(&frame.bytes).contains("CANARY-cli"));
    generation
        .pending
        .lock()
        .unwrap()
        .calls
        .get_mut(&frame.id)
        .unwrap()
        .dispatched = true;
    let fingerprint = format!("glab-cli:{}", "a".repeat(64));
    assert!(receive_frame(&generation, serde_json::to_vec(&json!({"id":frame.id,"result":{
        "provider":"gitlab", "origin":"https://example.test", "account":"alice", "sourceFingerprint":fingerprint
    }})).unwrap().as_slice()));
    let snapshot = lookup.await.unwrap();
    assert!(snapshot.value().is_none());
    assert!(!format!("{snapshot:?}").contains("glab-cli:"));
    let request = PullRequestRef {
        cwd: "/repo".into(),
        host: "example.test".into(),
        repository: "team/repo".into(),
        number: 1.try_into().unwrap(),
    };
    let context = ExecutionContext {
        execution: "machine".into(),
        operation: ForgeOperation::PullRequestSummary,
    };
    let fence = DispatchFence {
        snapshot: snapshot.clone(),
        state: Arc::new(Mutex::new(super::super::State::default())),
        invalidated: Arc::new(AtomicBool::new(false)),
    };
    let mut read = backend
        .dispatch_operation(
            &request,
            &context,
            snapshot.identity(),
            snapshot.value(),
            fence,
        )
        .unwrap();
    assert!(poll!(read.as_mut()).is_pending());
    let frame = receiver.recv().await.unwrap();
    let json: Value = serde_json::from_slice(&frame.bytes).unwrap();
    assert_eq!(json["params"]["credential"]["source"], "glab-cli");
    assert!(json["params"]["credential"].get("value").is_none());
    assert!(!format!("{frame:?}").contains("CANARY-cli"));
    assert!(!String::from_utf8_lossy(&frame.bytes).contains("CANARY-cli"));
    generation
        .pending
        .lock()
        .unwrap()
        .calls
        .get_mut(&frame.id)
        .unwrap()
        .dispatched = true;
    assert!(receive_frame(
        &generation,
        serde_json::to_vec(
            &json!({"id":frame.id,"error":{"code":"unavailable","message":"CANARY-cli"}})
        )
        .unwrap()
        .as_slice()
    ));
    let error = read.await.unwrap_err();
    assert!(!format!("{error:?} {error}").contains("CANARY-cli"));
}

#[tokio::test]
async fn bitbucket_kind_is_serialized_on_the_private_frame() {
    let (generation, mut receiver) = generation();
    let backend = HelperBackend::new(HelperConfig {
        program: "unused".into(),
        args: vec![],
        initialize: json!({}),
        timeout: Duration::from_secs(5),
        initialization_timeout: None,
        run_as_node: false,
    });
    *backend.inner.machine.lock().unwrap() = Machine::Ready(generation.clone());
    for kind in [SecretKind::ApiToken, SecretKind::AccessToken] {
        let snapshot = CredentialSnapshot::external(
            CredentialMetadata {
                provider: "bitbucket".into(),
                origin: "https://example.test".into(),
                account: Some("same@example.test".into()),
                secret_kind: Some(kind),
            },
            SecretValue::new("CANARY-kind"),
        )
        .unwrap();
        let request = PullRequestRef {
            cwd: "/repo".into(),
            host: "example.test".into(),
            repository: "team/repo".into(),
            number: 1.try_into().unwrap(),
        };
        let context = ExecutionContext {
            execution: "machine".into(),
            operation: ForgeOperation::PullRequestSummary,
        };
        let fence = DispatchFence {
            snapshot: snapshot.clone(),
            state: Arc::new(Mutex::new(super::super::State::default())),
            invalidated: Arc::new(AtomicBool::new(false)),
        };
        let mut read = backend
            .dispatch_operation(
                &request,
                &context,
                snapshot.identity(),
                snapshot.value(),
                fence,
            )
            .unwrap();
        assert!(poll!(read.as_mut()).is_pending());
        let frame = receiver.recv().await.unwrap();
        let json: Value = serde_json::from_slice(&frame.bytes).unwrap();
        assert_eq!(
            json["params"]["credential"]["secretKind"],
            serde_json::to_value(kind).unwrap()
        );
        generation
            .pending
            .lock()
            .unwrap()
            .calls
            .get_mut(&frame.id)
            .unwrap()
            .dispatched = true;
        assert!(receive_frame(
            &generation,
            serde_json::to_vec(
                &json!({"id":frame.id,"error":{"code":"unavailable","message":"fixed"}})
            )
            .unwrap()
            .as_slice()
        ));
        assert!(read.await.is_err());
    }
}

struct GatedWriter {
    ready: Arc<AtomicBool>,
    entered: Arc<tokio::sync::Notify>,
    waker: Arc<Mutex<Option<std::task::Waker>>>,
    received: Arc<Mutex<Vec<u8>>>,
}
impl AsyncWrite for GatedWriter {
    fn poll_write(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        bytes: &[u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        if !self.ready.load(Ordering::SeqCst) {
            *self.waker.lock().unwrap() = Some(cx.waker().clone());
            self.entered.notify_one();
            return std::task::Poll::Pending;
        }
        self.received.lock().unwrap().extend_from_slice(bytes);
        std::task::Poll::Ready(Ok(bytes.len()))
    }
    fn poll_flush(
        self: std::pin::Pin<&mut Self>,
        _: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::task::Poll::Ready(Ok(()))
    }
    fn poll_shutdown(
        self: std::pin::Pin<&mut Self>,
        _: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::task::Poll::Ready(Ok(()))
    }
}

#[tokio::test]
async fn blocked_first_write_rechecks_rotation_and_disconnect_before_sending_any_byte() {
    for disconnect in [false, true] {
        let dir = scratch();
        let store = CredentialStore::open(dir.path().join("credentials")).unwrap();
        let id = store
            .create(
                metadata(),
                CredentialMaterial::Value(SecretValue::new("CANARY-blocked")),
            )
            .unwrap();
        let snapshot = store.source(id.clone(), None).snapshot().await.unwrap();
        let fence = DispatchFence {
            snapshot,
            state: Arc::new(Mutex::new(super::super::State::default())),
            invalidated: Arc::new(AtomicBool::new(false)),
        };
        let (generation, receiver) = generation();
        let wire_id = next_id().unwrap();
        let frame = PreparedFrame {
            id: wire_id,
            bytes: encode(
                wire_id,
                "pr.get",
                json!({"credential": {"value":"CANARY-blocked"}}),
            )
            .unwrap(),
            fence: Some(fence),
            identity: None,
        };
        let mut call = Box::pin(generation.call_prepared(
            frame,
            false,
            tokio::time::Instant::now() + Duration::from_secs(5),
        ));
        assert!(poll!(call.as_mut()).is_pending());
        let ready = Arc::new(AtomicBool::new(false));
        let entered = Arc::new(tokio::sync::Notify::new());
        let waker = Arc::new(Mutex::new(None));
        let received = Arc::new(Mutex::new(Vec::new()));
        let writer = GatedWriter {
            ready: ready.clone(),
            entered: entered.clone(),
            waker: waker.clone(),
            received: received.clone(),
        };
        let task = tokio::spawn(writer_task(generation.clone(), writer, receiver));
        entered.notified().await;
        if disconnect {
            store.disconnect(&id).unwrap();
        } else {
            store
                .rotate(
                    &id,
                    metadata(),
                    CredentialMaterial::Value(SecretValue::new("new")),
                )
                .unwrap();
        }
        ready.store(true, Ordering::SeqCst);
        waker.lock().unwrap().take().unwrap().wake();
        assert_eq!(call.await, Err(ForgeError::Invalidated));
        assert!(received.lock().unwrap().is_empty());
        generation.retire(ForgeError::Transport);
        task.await.unwrap();
    }
}

#[tokio::test]
async fn writer_fences_current_rotated_and_disconnected_snapshots_and_redacts_debug() {
    for mode in ["current", "rotate", "disconnect"] {
        let dir = scratch();
        let store = CredentialStore::open(dir.path().join("credentials")).unwrap();
        let id = store
            .create(
                metadata(),
                CredentialMaterial::Value(SecretValue::new("CANARY-writer-secret")),
            )
            .unwrap();
        let snapshot = store.source(id.clone(), None).snapshot().await.unwrap();
        let state = Arc::new(Mutex::new(super::super::State::default()));
        let fence = DispatchFence {
            snapshot,
            state,
            invalidated: Arc::new(AtomicBool::new(false)),
        };
        let (generation, receiver) = generation();
        let wire_id = next_id().unwrap();
        let bytes = encode(
            wire_id,
            "pr.get",
            json!({"credential":{"value":"CANARY-writer-secret"}}),
        )
        .unwrap();
        let prepared = PreparedFrame {
            id: wire_id,
            bytes,
            fence: Some(fence),
            identity: None,
        };
        assert!(!format!("{prepared:?}").contains("CANARY-writer-secret"));
        let (slot, byte_permit) = generation.try_reserve(prepared.bytes.len()).unwrap();
        let queued = Frame {
            id: wire_id,
            bytes: prepared.bytes.clone(),
            cancellation: false,
            fence: None,
            deadline: tokio::time::Instant::now() + Duration::from_secs(5),
            _slot: slot,
            _bytes: byte_permit,
        };
        assert!(!format!("{queued:?}").contains("CANARY-writer-secret"));
        drop(queued);
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        let mut call = Box::pin(generation.call_prepared(prepared, false, deadline));
        assert!(poll!(call.as_mut()).is_pending());
        if mode == "rotate" {
            store
                .rotate(
                    &id,
                    metadata(),
                    CredentialMaterial::Value(SecretValue::new("rotated")),
                )
                .unwrap();
        } else if mode == "disconnect" {
            store.disconnect(&id).unwrap();
        }
        let (writer, mut reader) = tokio::io::duplex(4096);
        let task = tokio::spawn(writer_task(generation.clone(), writer, receiver));
        if mode == "current" {
            let mut bytes = vec![0; 4096];
            let n = reader.read(&mut bytes).await.unwrap();
            assert!(
                std::str::from_utf8(&bytes[..n])
                    .unwrap()
                    .contains("CANARY-writer-secret")
            );
            assert!(receive_frame(
                &generation,
                serde_json::to_string(&json!({"id":wire_id,"result":{}}))
                    .unwrap()
                    .as_bytes()
            ));
            assert_eq!(call.await, Ok(json!({})));
        } else {
            let mut probe = [0u8; 4096];
            let result = tokio::select! {
                result = &mut call => result,
                read = reader.read(&mut probe) => panic!("{mode} wrote {} bytes before its fence", read.unwrap()),
            };
            assert_eq!(result, Err(ForgeError::Invalidated));
            generation.retire(ForgeError::Transport);
            let mut bytes = Vec::new();
            reader.read_to_end(&mut bytes).await.unwrap();
            assert!(bytes.is_empty(), "{mode} wrote bytes");
        }
        generation.retire(ForgeError::Transport);
        task.await.unwrap();
        assert!(!format!("{:?}", ForgeError::Invalidated).contains("CANARY-writer-secret"));
    }
}

#[test]
fn pause_updates_are_bounded_identity_bound_and_follow_the_helper() {
    let backend = HelperBackend::new(HelperConfig {
        program: "unused".into(),
        args: vec![],
        initialize: json!({}),
        timeout: Duration::from_secs(5),
        initialization_timeout: None,
        run_as_node: false,
    });
    let (mut generation, _receiver) = generation();
    Arc::get_mut(&mut generation).unwrap().owner = Arc::downgrade(&backend.inner);
    let snapshot =
        CredentialSnapshot::external(metadata(), SecretValue::new("CANARY-pause-secret")).unwrap();
    let identity = snapshot.identity().clone();
    let long = epoch_ms() + 120_000;
    let short = long - 30_000;
    let update = |until: u64| json!({"identity": wire_identity(&identity), "mechanism": "rate-limit-backoff", "until": until});
    let pending = |id: u64| {
        let (answer, _rx) = oneshot::channel();
        generation.pending.lock().unwrap().calls.insert(
            id,
            Pending {
                answer,
                dispatched: true,
                shutdown: false,
                identity: Some(identity.clone()),
            },
        );
    };
    let receive = |id: u64, pauses: Value| {
        receive_frame(
            &generation,
            &serde_json::to_vec(&json!({"id":id, "result":{}, "pauses":pauses})).unwrap(),
        )
    };
    let id = test_wire_id();
    pending(id);
    assert!(receive(id, json!([update(long)])));
    let id = test_wire_id();
    pending(id);
    assert!(receive(id, json!([update(short)])));
    // The helper's latest report is its current state (a later answer is a later state).
    assert_eq!(
        backend
            .inner
            .pauses
            .lock()
            .unwrap()
            .get(&(identity.clone(), PauseMechanism::RateLimitBackoff)),
        Some(&short)
    );
    for malformed in [
        json!([update(long), update(long)]),
        json!([update(long), update(long), update(long)]),
        json!([{"identity":wire_identity(&identity),"mechanism":"unknown","until":long}]),
        json!([{"identity":wire_identity(&identity),"mechanism":"rate-limit-backoff","until":-1}]),
        json!([{"identity":{"provider":"forged"},"mechanism":"rate-limit-backoff","until":long}]),
        json!([{"identity":wire_identity(&identity),"mechanism":"rate-limit-backoff","until":long,"value":"CANARY-pause-secret"}]),
    ] {
        let id = test_wire_id();
        pending(id);
        assert!(!receive(id, malformed));
    }
    generation.retired.store(true, Ordering::SeqCst);
    let id = test_wire_id();
    pending(id);
    assert!(!receive(id, json!([update(long)])));
    assert_eq!(
        backend
            .inner
            .pauses
            .lock()
            .unwrap()
            .get(&(identity.clone(), PauseMechanism::RateLimitBackoff)),
        Some(&short)
    );
    assert!(
        !format!("{:?} {:?}", identity, backend.inner.pauses.lock().unwrap())
            .contains("CANARY-pause-secret")
    );
}

#[test]
fn newer_snapshots_survive_reversed_responses_and_helper_restart() {
    let backend = HelperBackend::new(HelperConfig {
        program: "unused".into(),
        args: vec![],
        initialize: json!({}),
        timeout: Duration::from_secs(5),
        initialization_timeout: None,
        run_as_node: false,
    });
    let (mut running, _receiver) = generation();
    Arc::get_mut(&mut running).unwrap().owner = Arc::downgrade(&backend.inner);
    let snapshot =
        CredentialSnapshot::external(metadata(), SecretValue::new("CANARY-revision-secret"))
            .unwrap();
    let identity = snapshot.identity().clone();
    let until = epoch_ms() + 600_000;
    let send = |revision: u64, pauses: Value, cancelled: bool| {
        let id = test_wire_id();
        if cancelled {
            running.pending.lock().unwrap().late.insert(
                id,
                Late {
                    identity: Some(identity.clone()),
                    dispatched: true,
                    expires: tokio::time::Instant::now() + Duration::from_secs(5),
                    kind: LateKind::Request,
                },
            );
        } else {
            let (answer, _rx) = oneshot::channel();
            running.pending.lock().unwrap().calls.insert(
                id,
                Pending {
                    answer,
                    dispatched: true,
                    shutdown: false,
                    identity: Some(identity.clone()),
                },
            );
        }
        let mut frame = json!({"id": id, "snapshotRevision": revision, "pauses": pauses, "quota": [{"resource":"graphql", "limit":5000, "remaining": if revision.is_multiple_of(2) {0} else {5000}, "resetAtMs":until, "restored":false}]});
        if cancelled {
            frame["error"] = json!({"code":"cancelled", "message":"cancelled"});
        } else {
            frame["result"] = json!({});
        }
        receive_frame(&running, &serde_json::to_vec(&frame).unwrap())
    };
    let pause = |mechanism| json!({"identity": wire_identity(&identity), "mechanism": mechanism, "until": until});
    assert!(send(2, json!([pause("primary-graphql")]), false));
    assert!(send(2, json!([]), false));
    assert!(!send(0, json!([]), false));
    assert!(send(1, json!([]), false));
    assert!(send(1, json!([]), true));
    assert_eq!(
        backend.quota_report()[0].quota.as_ref().unwrap().buckets[0].remaining,
        0
    );
    assert_eq!(
        backend.quota_report()[0].pauses,
        vec![("primary-graphql", until)]
    );
    assert!(send(
        4,
        json!([pause("primary-graphql"), pause("primary-core")]),
        true
    ));
    assert!(send(3, json!([]), false));
    assert_eq!(
        backend.quota_report()[0].quota.as_ref().unwrap().buckets[0].remaining,
        0
    );
    let (mut restarted, _rx) = generation();
    Arc::get_mut(&mut restarted).unwrap().owner = Arc::downgrade(&backend.inner);
    let frame = PreparedFrame {
        id: test_wire_id(),
        bytes: serde_json::to_vec(&json!({"id": 1, "method":"pr.get", "params": {}})).unwrap(),
        fence: None,
        identity: Some(identity),
    };
    let restored: Value = serde_json::from_slice(
        &backend
            .inner
            .restore_frame(&restarted, frame)
            .unwrap()
            .bytes,
    )
    .unwrap();
    let mut mechanisms: Vec<_> = restored["params"]["pauses"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["mechanism"].as_str().unwrap())
        .collect();
    mechanisms.sort_unstable();
    assert_eq!(mechanisms, vec!["primary-core", "primary-graphql"]);
    assert!(!restored.to_string().contains("CANARY-revision-secret"));
}

/// A pause the helper stops reporting (it saw fresh quota) must leave the host's mirror, or the
/// host keeps handing it back to the helper until its old deadline.
#[test]
fn a_pause_the_helper_no_longer_reports_is_cleared() {
    let backend = HelperBackend::new(HelperConfig {
        program: "unused".into(),
        args: vec![],
        initialize: json!({}),
        timeout: Duration::from_secs(5),
        initialization_timeout: None,
        run_as_node: false,
    });
    let (mut generation, _receiver) = generation();
    Arc::get_mut(&mut generation).unwrap().owner = Arc::downgrade(&backend.inner);
    let snapshot =
        CredentialSnapshot::external(metadata(), SecretValue::new("CANARY-lift-secret")).unwrap();
    let identity = snapshot.identity().clone();
    let until = epoch_ms() + 3_600_000;
    let receive = |pauses: Value| {
        let id = test_wire_id();
        let (answer, _rx) = oneshot::channel();
        generation.pending.lock().unwrap().calls.insert(
            id,
            Pending {
                answer,
                dispatched: true,
                shutdown: false,
                identity: Some(identity.clone()),
            },
        );
        receive_frame(
            &generation,
            &serde_json::to_vec(&json!({"id":id, "result":{}, "pauses":pauses})).unwrap(),
        )
    };
    let reserve = json!({"identity": wire_identity(&identity), "mechanism": "primary-quota-reserve", "until": until});
    assert!(receive(json!([reserve])));
    assert!(
        backend
            .inner
            .pauses
            .lock()
            .unwrap()
            .contains_key(&(identity.clone(), PauseMechanism::PrimaryQuotaReserve))
    );
    assert!(receive(json!([])));
    assert_eq!(
        backend
            .inner
            .pauses
            .lock()
            .unwrap()
            .get(&(identity.clone(), PauseMechanism::PrimaryQuotaReserve)),
        None,
        "the helper's current report replaces the host's copy"
    );
}

/// The host keeps pauses only to restore them into a restarted helper. Sent with every request,
/// they overwrite whatever fresh quota the running helper observed since.
#[test]
fn a_stored_pause_goes_only_into_the_first_request_of_a_helper_generation() {
    let backend = HelperBackend::new(HelperConfig {
        program: "unused".into(),
        args: vec![],
        initialize: json!({}),
        timeout: Duration::from_secs(5),
        initialization_timeout: None,
        run_as_node: false,
    });
    let snapshot =
        CredentialSnapshot::external(metadata(), SecretValue::new("CANARY-restore-secret"))
            .unwrap();
    let identity = snapshot.identity().clone();
    backend.inner.pauses.lock().unwrap().insert(
        (identity.clone(), PauseMechanism::PrimaryQuotaReserve),
        epoch_ms() + 3_600_000,
    );
    let frame = || PreparedFrame {
        id: test_wire_id(),
        bytes: serde_json::to_vec(&json!({"id": 1, "method": "pr.get", "params": {}})).unwrap(),
        fence: None,
        identity: Some(identity.clone()),
    };
    let sent = |frame: PreparedFrame| -> Value { serde_json::from_slice(&frame.bytes).unwrap() };
    let (mut running, _receiver) = generation();
    Arc::get_mut(&mut running).unwrap().owner = Arc::downgrade(&backend.inner);
    let first = sent(backend.inner.restore_frame(&running, frame()).unwrap());
    assert_eq!(
        first["params"]["pauses"][0]["mechanism"],
        "primary-quota-reserve"
    );
    // Until the helper answers, every request carries them: the first may be refused or
    // cancelled before it ran, and a concurrent one must not run without them.
    let concurrent = sent(backend.inner.restore_frame(&running, frame()).unwrap());
    assert_eq!(
        concurrent["params"]["pauses"][0]["mechanism"],
        "primary-quota-reserve"
    );
    let id = test_wire_id();
    let (answer, _rx) = oneshot::channel();
    running.pending.lock().unwrap().calls.insert(
        id,
        Pending {
            answer,
            dispatched: true,
            shutdown: false,
            identity: Some(identity.clone()),
        },
    );
    let until = epoch_ms() + 3_600_000;
    assert!(receive_frame(
        &running,
        &serde_json::to_vec(&json!({"id": id, "result": {}, "pauses": [{"identity": wire_identity(&identity), "mechanism": "primary-quota-reserve", "until": until}]})).unwrap(),
    ));
    let second = sent(backend.inner.restore_frame(&running, frame()).unwrap());
    assert!(
        second["params"].get("pauses").is_none(),
        "a running helper keeps its own pause state: {second}"
    );
    // A restarted helper gets the stored pause once more.
    let (restarted, _receiver) = generation();
    let third = sent(backend.inner.restore_frame(&restarted, frame()).unwrap());
    assert_eq!(
        third["params"]["pauses"][0]["mechanism"],
        "primary-quota-reserve"
    );
}

#[test]
fn quota_reports_are_kept_per_credential_and_malformed_ones_refused() {
    let backend = HelperBackend::new(HelperConfig {
        program: "unused".into(),
        args: vec![],
        initialize: json!({}),
        timeout: Duration::from_secs(5),
        initialization_timeout: None,
        run_as_node: false,
    });
    let (mut generation, _receiver) = generation();
    Arc::get_mut(&mut generation).unwrap().owner = Arc::downgrade(&backend.inner);
    let snapshot =
        CredentialSnapshot::external(metadata(), SecretValue::new("CANARY-quota-secret")).unwrap();
    let identity = snapshot.identity().clone();
    let until = epoch_ms() + 600_000;
    let receive = |extra: Value| {
        let id = test_wire_id();
        let (answer, _rx) = oneshot::channel();
        generation.pending.lock().unwrap().calls.insert(
            id,
            Pending {
                answer,
                dispatched: true,
                shutdown: false,
                identity: Some(identity.clone()),
            },
        );
        let mut frame = json!({"id": id, "result": {}});
        for (key, value) in extra.as_object().unwrap() {
            frame[key] = value.clone();
        }
        receive_frame(&generation, &serde_json::to_vec(&frame).unwrap())
    };
    let bucket = |resource: &str, remaining: u64| json!({"resource": resource, "limit": 5000, "remaining": remaining, "resetAtMs": until, "restored": false});
    assert!(receive(json!({
        "pauses": [{"identity": wire_identity(&identity), "mechanism": "primary-quota-reserve", "until": until}],
        "quota": [bucket("core", 100), bucket("graphql", 4948)],
    })));
    #[derive(Clone)]
    struct Capture(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);
    impl std::io::Write for Capture {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let captured = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let writer = Capture(captured.clone());
    let subscriber = tracing_subscriber::fmt()
        .without_time()
        .with_ansi(false)
        .with_writer(move || writer.clone())
        .finish();
    let refusal = json!({"refusals": [{"sequence": 1, "operation": "getIssue", "status": 403, "resource": "core", "hasRetryAfter": false, "hasReset": true, "kind": "secondary", "attempt": 1, "until": until}]});
    tracing::subscriber::with_default(subscriber, || {
        assert!(receive(refusal.clone()));
        assert!(receive(refusal));
    });
    let log = String::from_utf8(captured.lock().unwrap().clone()).unwrap();
    assert_eq!(log.matches("GitHub rate limit refusal").count(), 1);
    for field in [
        "getIssue",
        "403",
        "core",
        "secondary",
        "attempt=1",
        "has_retry_after=false",
        "has_reset=true",
    ] {
        assert!(log.contains(field), "missing {field} in {log}");
    }
    assert!(log.contains(&until.to_string()));
    assert!(!log.contains("CANARY-quota-secret"));
    let reports = backend.quota_report();
    assert_eq!(reports.len(), 1);
    let report = &reports[0];
    assert_eq!(report.identity, identity);
    assert_eq!(report.refusals.len(), 1);
    assert_eq!(report.refusals[0].operation, "getIssue");
    assert_eq!(report.refusals[0].status, 403);
    assert_eq!(report.refusals[0].kind, "secondary");
    assert_eq!(report.refusals[0].attempt, 1);
    assert_eq!(report.refusals[0].until, until);
    assert_eq!(report.pauses, vec![("primary-quota-reserve", until)]);
    let buckets = &report.quota.as_ref().unwrap().buckets;
    assert_eq!(
        buckets
            .iter()
            .map(|b| (b.resource.as_str(), b.remaining))
            .collect::<Vec<_>>(),
        vec![("core", 100), ("graphql", 4948)]
    );
    assert!(receive(json!({
        "pauses": [
            {"identity": wire_identity(&identity), "mechanism": "primary-search", "until": until},
            {"identity": wire_identity(&identity), "mechanism": "reserve-core", "until": until}
        ],
        "quota": [bucket("core", 100), bucket("graphql", 4948), bucket("search", 0), bucket("code_search", 8)]
    })));
    let updated = backend.quota_report();
    assert_eq!(
        updated[0].pauses,
        vec![("primary-search", until), ("reserve-core", until)]
    );
    assert_eq!(updated[0].quota.as_ref().unwrap().buckets.len(), 4);
    for malformed in [
        json!({"quota": [bucket("bogus", 1)]}),
        json!({"quota": [bucket("core", 1), bucket("core", 2)]}),
        json!({"quota": [{"resource": "core", "limit": 1, "remaining": 1, "resetAtMs": until, "restored": false, "value": "CANARY-quota-secret"}]}),
        json!({"quota": {"core": 1}}),
        json!({"refusals": [{"sequence": 2, "operation": "https://evil/secret", "status": 403, "resource": "core", "hasRetryAfter": false, "hasReset": true, "kind": "secondary", "attempt": 1, "until": until}]}),
        json!({"other": []}),
    ] {
        assert!(!receive(malformed));
    }
    let late_id = test_wire_id();
    generation.pending.lock().unwrap().late.insert(
        late_id,
        Late {
            identity: Some(identity.clone()),
            dispatched: true,
            expires: tokio::time::Instant::now() + Duration::from_secs(5),
            kind: LateKind::Request,
        },
    );
    let late = json!({"id": late_id, "error": {"code": "cancelled", "message": "cancelled"}, "refusals": [{"sequence": 2, "operation": "getIssue", "status": 403, "resource": "core", "hasRetryAfter": false, "hasReset": false, "kind": "secondary", "attempt": 2, "until": until}], "pauses": [{"identity": wire_identity(&identity), "mechanism": "rate-limit-backoff", "until": until}]});
    assert!(receive_frame(
        &generation,
        &serde_json::to_vec(&late).unwrap()
    ));
    assert_eq!(backend.quota_report()[0].refusals.len(), 2);
    assert!(
        backend.quota_report()[0]
            .pauses
            .contains(&("rate-limit-backoff", until))
    );
    // A stale canceled response must not resurrect a pause a newer response cleared.
    assert!(receive(json!({"pauses": []})));
    let stale_id = test_wire_id();
    generation.pending.lock().unwrap().late.insert(
        stale_id,
        Late {
            identity: Some(identity.clone()),
            dispatched: true,
            expires: tokio::time::Instant::now() + Duration::from_secs(5),
            kind: LateKind::Request,
        },
    );
    let stale = json!({"id": stale_id, "error": {"code": "cancelled", "message": "cancelled"}, "refusals": [{"sequence": 1, "operation": "getIssue", "status": 403, "resource": "core", "hasRetryAfter": false, "hasReset": true, "kind": "secondary", "attempt": 1, "until": until}], "pauses": [{"identity": wire_identity(&identity), "mechanism": "rate-limit-backoff", "until": until}]});
    assert!(receive_frame(
        &generation,
        &serde_json::to_vec(&stale).unwrap()
    ));
    assert!(backend.quota_report()[0].pauses.is_empty());
    assert!(!format!("{:?}", backend.quota_report()).contains("CANARY-quota-secret"));
}

#[cfg(unix)]
#[tokio::test]
async fn spawn_propagates_electron_run_as_node_only_when_configured() {
    for run_as_node in [true, false] {
        let backend = HelperBackend::new(HelperConfig {
            program: PathBuf::from("/bin/sh"),
            args: vec![
                OsString::from("-c"),
                OsString::from("printf '%s' \"${ELECTRON_RUN_AS_NODE-UNSET}\""),
            ],
            initialize: json!({}),
            timeout: Duration::from_secs(10),
            initialization_timeout: None,
            run_as_node,
        });
        let (_generation, (mut child, _tree), stdin, mut stdout, _rx) =
            backend.inner.spawn().unwrap();
        drop(stdin);
        let mut output = String::new();
        tokio::time::timeout(Duration::from_secs(10), stdout.read_to_string(&mut output))
            .await
            .expect("helper stdout deadline")
            .expect("helper stdout read");
        let status = tokio::time::timeout(Duration::from_secs(10), child.wait())
            .await
            .expect("helper exit deadline")
            .expect("helper wait");
        assert!(status.success(), "helper exited with {status}");
        if run_as_node {
            assert_eq!(output, "1");
        } else {
            assert_eq!(output, "UNSET");
        }
    }
}

#[cfg(unix)]
thread_local! {
    static FORKS_ON_THIS_THREAD: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(unix)]
unsafe extern "C" fn count_fork_on_this_thread() {
    FORKS_ON_THIS_THREAD.with(|forks| forks.set(forks.get() + 1));
}

/// Forks made by the calling thread from now on. `fork` runs `pthread_atfork` prepare
/// handlers in the forking thread; `posix_spawn` never runs them.
#[cfg(unix)]
fn forks_on_this_thread() -> usize {
    static REGISTER: std::sync::Once = std::sync::Once::new();
    REGISTER.call_once(|| {
        // SAFETY: the handler only bumps a const-initialized thread-local counter.
        let result = unsafe { libc::pthread_atfork(Some(count_fork_on_this_thread), None, None) };
        assert_eq!(result, 0, "pthread_atfork");
    });
    FORKS_ON_THIS_THREAD.with(std::cell::Cell::get)
}

/// A helper that runs until its stdin closes.
#[cfg(unix)]
fn waiting_helper() -> Arc<HelperBackend> {
    Arc::new(HelperBackend::new(HelperConfig {
        program: PathBuf::from("/bin/sh"),
        args: vec![OsString::from("-c"), OsString::from("exec cat")],
        initialize: json!({}),
        timeout: Duration::from_secs(10),
        initialization_timeout: None,
        run_as_node: false,
    }))
}

/// Starts the waiting helper on the calling thread, reads its group and nice value while it
/// runs, then stops it by closing stdin and returns the nice value.
#[cfg(unix)]
async fn running_helper_nice(backend: &HelperBackend) -> i32 {
    let (_generation, (mut child, _tree), stdin, _stdout, _rx) = backend.inner.spawn().unwrap();
    let pid = child.id().unwrap();
    // SAFETY: plain syscalls reading our own running, unreaped child.
    let (group, nice) = unsafe {
        *errno_location() = 0;
        let nice = libc::getpriority(libc::PRIO_PROCESS, pid as libc::id_t);
        assert!(nice != -1 || *errno_location() == 0, "getpriority failed");
        (libc::getpgid(pid as libc::pid_t), nice)
    };
    assert_eq!(
        group, pid as libc::pid_t,
        "helper leads its own process group"
    );
    drop(stdin);
    let status = tokio::time::timeout(Duration::from_secs(10), child.wait())
        .await
        .expect("helper exit deadline")
        .expect("helper wait");
    assert!(status.success(), "helper exited with {status}");
    nice
}

#[cfg(unix)]
fn own_nice() -> i32 {
    // SAFETY: plain syscall; getpriority can legitimately return -1, so errno is checked.
    unsafe {
        *errno_location() = 0;
        let nice = libc::getpriority(libc::PRIO_PROCESS, 0);
        assert!(nice != -1 || *errno_location() == 0, "getpriority failed");
        nice
    }
}

/// A `pre_exec` hook makes std fork and exec instead of `posix_spawn`; on macOS such a fork
/// can abort the child in `_notify_fork_child` under parallel load (backlog P1 "pre_exec
/// forces fork+exec on macOS at host spawn sites").
#[cfg(unix)]
#[tokio::test]
async fn helper_spawn_uses_posix_spawn_without_forking() {
    let before_control = forks_on_this_thread();
    let mut control = std::process::Command::new("/bin/sh");
    control.args(["-c", "exit 0"]);
    // SAFETY: the hook does nothing; it only makes std take its fork path.
    unsafe {
        std::os::unix::process::CommandExt::pre_exec(&mut control, || Ok(()));
    }
    assert!(control.status().unwrap().success());
    assert_eq!(
        forks_on_this_thread(),
        before_control + 1,
        "the detector counts a pre_exec spawn on this thread"
    );

    let backend = waiting_helper();
    let before = forks_on_this_thread();
    running_helper_nice(&backend).await;
    assert_eq!(forks_on_this_thread(), before, "helper spawn forked");
}

/// The helper runs 10 nice levels below the thread that spawned it, capped at 19, in its own
/// process group, and stops when its stdin closes.
#[cfg(unix)]
#[tokio::test]
async fn helper_runs_ten_nice_levels_below_its_spawner() {
    let spawner = own_nice();
    let backend = waiting_helper();
    assert_eq!(running_helper_nice(&backend).await, (spawner + 10).min(19));
}

/// Linux keeps a nice value per thread: a spawning thread that is already niced passes its
/// own value on, and the helper goes 10 below that.
#[cfg(target_os = "linux")]
#[test]
fn helper_respects_an_already_niced_spawning_thread() {
    let process = own_nice();
    let (spawner, helper) = std::thread::spawn(|| {
        let target = (own_nice() + 3).min(19);
        // SAFETY: on Linux PRIO_PROCESS with 0 changes only this short-lived test thread.
        assert_eq!(
            unsafe { libc::setpriority(libc::PRIO_PROCESS, 0, target) },
            0
        );
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let backend = waiting_helper();
        let helper = runtime.block_on(running_helper_nice(&backend));
        (own_nice(), helper)
    })
    .join()
    .unwrap();
    assert_eq!(spawner, (process + 3).min(19));
    assert_eq!(helper, (spawner + 10).min(19));
}

/// A helper that exits before the host lowers it is not refused: its exit is left to
/// `child_task`, as with the old pre-exec hook. (On macOS an exited, unreaped leader no longer
/// answers setpriority.)
#[cfg(unix)]
#[tokio::test]
async fn lowering_an_already_exited_helper_is_not_an_error() {
    let mut child = Command::new("/bin/sh")
        .args(["-c", "exit 0"])
        .process_group(0)
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let pid = child.id().unwrap();
    tokio::time::timeout(Duration::from_secs(10), async {
        while !child_exited_unreaped(pid).unwrap() {
            // discipline-allow: test-fixed-sleep bounded poll interval under the 10 s exit deadline, not a fixed wait before a read
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("helper exit deadline");
    assert!(lower_helper_priority(pid).is_ok());
    assert!(child.wait().await.unwrap().success());
}

#[test]
fn allowed_env_vars_include_required_windows_keys() {
    for key in [
        "SYSTEMROOT",
        "WINDIR",
        "USERPROFILE",
        "APPDATA",
        "LOCALAPPDATA",
        "HOMEDRIVE",
        "HOMEPATH",
        "PROGRAMDATA",
        "SYSTEMDRIVE",
        "COMSPEC",
        "PATHEXT",
    ] {
        assert!(
            ALLOWED_ENV_VARS.contains(&key),
            "missing Windows env key {key} in ALLOWED_ENV_VARS"
        );
    }
}
