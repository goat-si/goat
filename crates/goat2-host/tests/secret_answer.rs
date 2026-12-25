//! End-to-end integration tests for Blocker S6: `Command::AnswerSecretRequest`, `Host`
//! `SecretRequests` / `HostSecretLedger` wiring, `handoff.create` delivery, `secret_reader`
//! wiring, and `docs/structure/71` I-3 redaction / zero-dedupe invariants.

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_mcp_dispatch::HostMcp as _;
use goat2_host_testkit as _;

use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use goat2_contracts::{
    AgentSurfaceErrorCode, ClientFrame, LogEvent, ModelSelection, RequestId, RequestKind,
    RequestOpened, RequestOrigin, RequestOutcome, RequestSecret, RequestSecretDelivery,
    RequestSecretInput, SecretReference, SecretRequestAnswer, SecretRequestFailureReason,
    SecretRequestKind, SecretRequestKindKnown, ThreadId, ThreadKind,
};
use goat2_host::api::{Caller, McpHost, SurfaceResult, ThreadLive, WsHost};
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::fake::{FakeCall, FakeEngine, FakeScript};
use goat2_host::pressure::{Sample, Sampler};
use goat2_host::secrets::{
    FillTarget, LoginDelivery, ReferenceReader, SECRET_REF_TTL_MS, SecretRef, SecretValue,
};
use goat2_host::stall::StallRecorder;
use goat2_host::store::LaneAStore;
use tracing_subscriber::Layer;
use tracing_subscriber::layer::SubscriberExt;

const START_MS: i64 = 1_760_000_000_000;
const ORIGIN: &str = "https://github.com";

#[derive(Debug)]
struct QuietMachine;

impl Sampler for QuietMachine {
    fn sample(&self) -> Sample {
        Sample {
            load_per_core: Some(0.1),
            memory_free_ratio: Some(0.6),
            ..Sample::default()
        }
    }
}

struct StaticReader {
    provider: String,
    reference: String,
    value: Result<String, ()>,
}

#[async_trait]
impl ReferenceReader for StaticReader {
    async fn read(&self, reference: &SecretReference) -> Result<SecretValue, ()> {
        if reference.provider == self.provider && reference.reference == self.reference {
            self.value.clone().map(SecretValue::new)
        } else {
            Err(())
        }
    }
}

struct Harness {
    host: Host,
    fake: FakeEngine,
    clock: Arc<AtomicI64>,
    dir: tempfile::TempDir,
}

async fn setup(reader: Option<Arc<dyn ReferenceReader>>) -> Harness {
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(AtomicI64::new(START_MS));
    let clock_fn = clock.clone();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let fake = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    let mut opts = HostOptions::new(
        dir.path().to_path_buf(),
        1,
        "ui-token".into(),
        dir.path().display().to_string(),
    );
    opts.max_runs = Some(goat2_contracts::limits::MAX_CONCURRENT_RUNS);
    opts.pressure_sampler = Some(Arc::new(QuietMachine));
    opts.secret_reader = reader;
    opts.secret_clock = Some(Arc::new(move || clock_fn.load(Ordering::SeqCst)));
    let host = Host::open(
        opts,
        Arc::new(store),
        Arc::new(fake.clone()),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.start(&[]).await.unwrap();
    Harness {
        host,
        fake,
        clock,
        dir,
    }
}

async fn start_running_thread(h: &Harness, title: &str) -> (ThreadId, Caller) {
    let reply = h
        .host
        .command(ClientFrame::StartThread {
            additional_workspace_roots: None,
            context_records: None,
            interaction_mode: None,
            req_id: format!("req-{title}"),
            client_request_id: format!("start-{title}"),
            project_id: None,
            kind: ThreadKind::User,
            title: Some(title.into()),
            bot_id: None,
            parent: None,
            side_chat_of: None,
            machine: None,
            model_selection: Some(ModelSelection {
                instance_id: "codex".into(),
                model: "gpt-6-astra".into(),
                options: None,
            }),
            runtime_mode: None,
            cwd: None,
            text: Some("start work".into()),
            mode: None,
            attachments: None,
            workspace_strategy: None,
        })
        .await
        .unwrap();
    let thread_id = reply.thread_id.unwrap();
    let (mut live, _) = h.host.watch_thread(&thread_id);
    tokio::time::timeout(Duration::from_secs(5), async {
        if h.host
            .store()
            .fold(&thread_id)
            .and_then(|f| f.active_run_id)
            .is_some()
        {
            return;
        }
        loop {
            if let ThreadLive::Line(line) = live.recv().await.unwrap()
                && matches!(line.event, LogEvent::RunStarted(_))
            {
                return;
            }
        }
    })
    .await
    .expect("run started");
    let caller = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let token = h.fake.calls().into_iter().rev().find_map(|c| match c {
                FakeCall::Start {
                    thread_id: tid,
                    mcp_token,
                    ..
                } if tid == thread_id => Some(mcp_token),
                _ => None,
            });
            if let Some(token) = token
                && let Some(grant) = h.host.mcp().grant(&token)
                && let Ok(caller) = h.host.mcp().caller(&grant).await
            {
                return caller;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("caller active");
    (thread_id, caller)
}

fn secret_input(
    kind: SecretRequestKindKnown,
    label: &str,
    client_request_id: &str,
    origin: Option<&str>,
    delivery: Option<RequestSecretDelivery>,
    timeout_ms: u64,
    wait: Option<bool>,
) -> RequestSecretInput {
    RequestSecretInput {
        kind: Some(kind),
        label: label.into(),
        reason: "Required for task.".into(),
        placeholder: None,
        delivery,
        origin: origin.map(str::to_owned),
        timeout_ms: Some(timeout_ms),
        client_request_id: Some(client_request_id.into()),
        wait,
    }
}

fn answer_frame(
    req_id: &str,
    client_request_id: &str,
    thread_id: &ThreadId,
    request_id: &RequestId,
    answer: SecretRequestAnswer,
) -> ClientFrame {
    ClientFrame::AnswerSecretRequest {
        req_id: req_id.into(),
        client_request_id: client_request_id.into(),
        thread_id: thread_id.clone(),
        machine: None,
        request_id: request_id.clone(),
        answer,
    }
}

async fn open_wait_false(host: &Host, caller: &Caller, input: RequestSecretInput) -> RequestId {
    match host.mcp().handoff_create(caller, input).await {
        SurfaceResult::NeedsHuman { handoff, .. } => RequestId::new(handoff.handoff_id),
        other => panic!("expected needs_human, got {other:?}"),
    }
}

async fn wait_for_open_secret(h: &Harness, thread_id: &ThreadId) -> RequestId {
    let (mut live, _) = h.host.watch_thread(thread_id);
    tokio::time::timeout(Duration::from_secs(5), async {
        if let Some(open) = h.host.store().fold(thread_id).and_then(|f| {
            f.open_requests
                .into_iter()
                .find(|r| r.kind == RequestKind::Secret)
        }) {
            return open.request_id;
        }
        loop {
            if let ThreadLive::Line(line) = live.recv().await.unwrap()
                && let LogEvent::RequestOpened(opened) = &line.event
                && opened.kind == RequestKind::Secret
            {
                return opened.request_id.clone();
            }
        }
    })
    .await
    .expect("secret request opened")
}

#[tokio::test]
async fn waiting_handoff_receives_secret_ref_and_enforces_origin_and_one_use() {
    let h = setup(None).await;
    let (thread_id, caller) = start_running_thread(&h, "wait-save").await;
    let canary = "S6_WAITING_SECRET_CANARY_99182";

    let (host_c, caller_c) = (h.host.clone(), caller.clone());
    let waiting = tokio::spawn(async move {
        host_c
            .mcp()
            .handoff_create(
                &caller_c,
                secret_input(
                    SecretRequestKindKnown::Secret,
                    "GitHub token",
                    "gh-tok-1",
                    Some("https://github.com/login"),
                    None,
                    30_000,
                    None, // default wait: true
                ),
            )
            .await
    });

    let request_id = wait_for_open_secret(&h, &thread_id).await;
    let reply = h
        .host
        .command(answer_frame(
            "ans-1",
            "ans-key-1",
            &thread_id,
            &request_id,
            SecretRequestAnswer::Save {
                secret: canary.into(),
            },
        ))
        .await
        .expect("answer accepted");
    assert_eq!(reply.deduped, None);

    let delivered = tokio::time::timeout(Duration::from_secs(5), waiting)
        .await
        .expect("waiting handoff woke")
        .unwrap();
    let secret_ref = match delivered {
        SurfaceResult::Ok { value, .. } => {
            assert_eq!(value["status"], "saved", "{value}");
            assert_eq!(value["requestId"], request_id.as_str(), "{value}");
            let sref = value["secretRef"].as_str().expect("secretRef returned");
            assert!(sref.starts_with("secret-ref:"), "{sref}");
            assert!(!value.to_string().contains(canary));
            SecretRef::new(sref)
        }
        other => panic!("expected saved surface result, got {other:?}"),
    };

    // Wrong origin is refused without consuming; right origin succeeds once.
    let secrets = h.host.secret_requests().expect("host secret_requests");
    assert_eq!(
        secrets
            .consume_for_origin(&secret_ref, &thread_id, "https://evil.example")
            .await
            .unwrap_err()
            .reason,
        SecretRequestFailureReason::OriginMismatch
    );
    let value = secrets
        .consume_for_origin(&secret_ref, &thread_id, ORIGIN)
        .await
        .expect("right origin consumes");
    assert_eq!(value.expose(), canary);
    assert_eq!(
        secrets
            .consume_for_origin(&secret_ref, &thread_id, ORIGIN)
            .await
            .unwrap_err()
            .reason,
        SecretRequestFailureReason::RefUnavailable
    );

    // Repeating with the same clientRequestId is NEVER cached/deduped; returns already_answered.
    let repeat_err = h
        .host
        .command(answer_frame(
            "ans-2",
            "ans-key-1",
            &thread_id,
            &request_id,
            SecretRequestAnswer::Save {
                secret: "OTHER_CANARY_NEVER_CACHED".into(),
            },
        ))
        .await
        .unwrap_err();
    assert_eq!(repeat_err.code, AgentSurfaceErrorCode::Conflict);
    assert_eq!(repeat_err.reason, "already_answered");

    // Reusing `ans-key-1` on an unrelated command does NOT trigger idempotency_conflict, proving
    // AnswerSecretRequest never wrote anything into DedupeCache.
    h.host
        .command(ClientFrame::RenameThread {
            machine: None,
            req_id: "ren-1".into(),
            client_request_id: "ans-key-1".into(),
            thread_id: thread_id.clone(),
            title: "renamed cleanly".into(),
        })
        .await
        .expect("DedupeCache has no entry for AnswerSecretRequest clientRequestId");

    h.host.shutdown().await;
}

#[tokio::test]
async fn wait_false_file_delivery_and_decline_work_end_to_end() {
    let h = setup(None).await;
    let (thread_id, caller) = start_running_thread(&h, "file-and-decline").await;
    let file_canary = "S6_FILE_SECRET_CANARY_77310";

    // 1. wait:false with delivery:file -> NeedsHuman -> AnswerSecretRequest -> collect returns file.
    let file_req = secret_input(
        SecretRequestKindKnown::Secret,
        "Webhook secret",
        "wh-file-1",
        None,
        Some(RequestSecretDelivery::File),
        30_000,
        Some(false),
    );
    let request_id = open_wait_false(&h.host, &caller, file_req.clone()).await;
    h.host
        .command(answer_frame(
            "file-ans",
            "file-ans-key",
            &thread_id,
            &request_id,
            SecretRequestAnswer::Save {
                secret: file_canary.into(),
            },
        ))
        .await
        .unwrap();
    let file_path = match h.host.mcp().handoff_create(&caller, file_req).await {
        SurfaceResult::Ok { value, .. } => {
            assert_eq!(value["status"], "saved", "{value}");
            assert!(!value.to_string().contains(file_canary));
            std::path::PathBuf::from(value["file"].as_str().expect("file path"))
        }
        other => panic!("expected saved file result, got {other:?}"),
    };
    assert_eq!(std::fs::read_to_string(&file_path).unwrap(), file_canary);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&file_path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }

    // 2. Decline wakes a waiting handoff and leaves nothing stored.
    let (host_c, caller_c) = (h.host.clone(), caller.clone());
    let waiting = tokio::spawn(async move {
        host_c
            .mcp()
            .handoff_create(
                &caller_c,
                secret_input(
                    SecretRequestKindKnown::Code,
                    "2FA code",
                    "code-decline-1",
                    Some(ORIGIN),
                    None,
                    30_000,
                    Some(true),
                ),
            )
            .await
    });
    let decline_id = wait_for_open_secret(&h, &thread_id).await;
    h.host
        .command(answer_frame(
            "dec-1",
            "dec-key-1",
            &thread_id,
            &decline_id,
            SecretRequestAnswer::Decline,
        ))
        .await
        .unwrap();
    let declined = tokio::time::timeout(Duration::from_secs(5), waiting)
        .await
        .expect("waiting handoff woke on decline")
        .unwrap();
    match declined {
        SurfaceResult::Ok { value, .. } => assert_eq!(value["status"], "declined", "{value}"),
        other => panic!("expected declined result, got {other:?}"),
    }
    assert!(
        h.host
            .secret_requests()
            .unwrap()
            .saved_ref(&thread_id, &decline_id)
            .is_none()
    );

    h.host.shutdown().await;
}

#[tokio::test]
async fn secret_reader_wires_reference_answers_and_fails_closed_without_provider() {
    let ref_canary = "S6_OP_REFERENCE_CANARY_55412";
    let reader: Arc<dyn ReferenceReader> = Arc::new(StaticReader {
        provider: "1password".into(),
        reference: "op://Vault/GitHub/token".into(),
        value: Ok(ref_canary.into()),
    });
    let h = setup(Some(reader)).await;
    let (thread_id, caller) = start_running_thread(&h, "ref-answer").await;
    let request_id = open_wait_false(
        &h.host,
        &caller,
        secret_input(
            SecretRequestKindKnown::Secret,
            "API key",
            "ref-1",
            None,
            None,
            30_000,
            Some(false),
        ),
    )
    .await;

    // Unknown provider fails closed with reference_unreadable and keeps the card open.
    let unreadable = h
        .host
        .command(answer_frame(
            "ref-bad",
            "ref-bad-key",
            &thread_id,
            &request_id,
            SecretRequestAnswer::Reference {
                reference: SecretReference {
                    provider: "unknown-vault".into(),
                    reference: "op://Vault/GitHub/token".into(),
                },
            },
        ))
        .await
        .unwrap_err();
    assert_eq!(unreadable.reason, "reference_unreadable");
    assert_eq!(unreadable.code, AgentSurfaceErrorCode::FailedPrecondition);
    assert!(unreadable.retryable);

    // Configured provider resolves through the wired host secret_reader.
    h.host
        .command(answer_frame(
            "ref-ok",
            "ref-ok-key",
            &thread_id,
            &request_id,
            SecretRequestAnswer::Reference {
                reference: SecretReference {
                    provider: "1password".into(),
                    reference: "op://Vault/GitHub/token".into(),
                },
            },
        ))
        .await
        .expect("reference answer succeeded");
    let secrets = h.host.secret_requests().unwrap();
    let sref = secrets.saved_ref(&thread_id, &request_id).unwrap();
    let scope = h.host.secret_scope(&thread_id).unwrap();
    assert_eq!(secrets.consume(&sref, &scope).unwrap().expose(), ref_canary);

    // Default host (no injected secret_reader) wires OnePasswordReader::from_data_dir and fails
    // closed for unconfigured providers without spawning `op`.
    let default_h = setup(None).await;
    let (tid2, caller2) = start_running_thread(&default_h, "default-reader").await;
    let req2 = open_wait_false(
        &default_h.host,
        &caller2,
        secret_input(
            SecretRequestKindKnown::Secret,
            "Token",
            "def-ref-1",
            None,
            None,
            30_000,
            Some(false),
        ),
    )
    .await;
    let err2 = default_h
        .host
        .command(answer_frame(
            "def-ref",
            "def-ref-key",
            &tid2,
            &req2,
            SecretRequestAnswer::Reference {
                reference: SecretReference {
                    provider: "1password".into(),
                    reference: "op://Vault/Missing/field".into(),
                },
            },
        ))
        .await
        .unwrap_err();
    assert_eq!(err2.reason, "reference_unreadable");

    h.host.shutdown().await;
    default_h.host.shutdown().await;
}

#[tokio::test]
async fn refusals_expiry_run_end_and_drop_cleanup_work_deterministically() {
    let h = setup(None).await;
    let (thread_id, caller) = start_running_thread(&h, "refusals-and-expiry").await;
    let secrets = h.host.secret_requests().unwrap();

    // 1. Empty clientRequestId -> invalid_request.
    let empty_key = h
        .host
        .command(answer_frame(
            "empty",
            "",
            &thread_id,
            &RequestId::new("sec_none"),
            SecretRequestAnswer::Decline,
        ))
        .await
        .unwrap_err();
    assert_eq!(empty_key.reason, "invalid_request");
    assert_eq!(empty_key.code, AgentSurfaceErrorCode::InvalidRequest);

    // 2. Kind mismatch & too-short password keep card open until valid login is saved.
    let login_id = open_wait_false(
        &h.host,
        &caller,
        secret_input(
            SecretRequestKindKnown::Login,
            "Site login",
            "login-1",
            Some(ORIGIN),
            None,
            30_000,
            Some(false),
        ),
    )
    .await;
    let mismatch = h
        .host
        .command(answer_frame(
            "mis",
            "mis-key",
            &thread_id,
            &login_id,
            SecretRequestAnswer::Save {
                secret: "not-a-login".into(),
            },
        ))
        .await
        .unwrap_err();
    assert_eq!(mismatch.reason, "answer_mismatch");
    assert_eq!(mismatch.code, AgentSurfaceErrorCode::InvalidRequest);

    let short = h
        .host
        .command(answer_frame(
            "short",
            "short-key",
            &thread_id,
            &login_id,
            SecretRequestAnswer::SaveLogin {
                username: "alice".into(),
                password: "abc".into(),
                authenticator_setup_key: None,
            },
        ))
        .await
        .unwrap_err();
    assert_eq!(short.reason, "too_short_for_sign_in");

    h.host
        .command(answer_frame(
            "login-ok",
            "login-ok-key",
            &thread_id,
            &login_id,
            SecretRequestAnswer::SaveLogin {
                username: "alice@example.com".into(),
                password: "LOGIN_PASS_CANARY_8821".into(),
                authenticator_setup_key: None,
            },
        ))
        .await
        .expect("valid login accepted after earlier refusals");
    let login_ref = secrets.saved_ref(&thread_id, &login_id).unwrap();
    let mut seen_user = String::new();
    let delivery = secrets
        .use_login(
            FillTarget {
                secret_ref: &login_ref,
                thread_id: &thread_id,
                origin: ORIGIN,
            },
            |item| {
                seen_user = item.username.clone();
                async move { Ok::<LoginDelivery, ()>(LoginDelivery::Complete) }
            },
        )
        .await
        .unwrap();
    assert_eq!(delivery, LoginDelivery::Complete);
    assert_eq!(seen_user, "alice@example.com");

    // 3. Request expiry via injected secret_clock (zero sleeps): closes Expired, stores nothing.
    let exp_id = open_wait_false(
        &h.host,
        &caller,
        secret_input(
            SecretRequestKindKnown::Secret,
            "Expiring token",
            "exp-req-1",
            None,
            None,
            5_000,
            Some(false),
        ),
    )
    .await;
    h.clock.fetch_add(5_001, Ordering::SeqCst);
    let exp_err = h
        .host
        .command(answer_frame(
            "exp-ans",
            "exp-ans-key",
            &thread_id,
            &exp_id,
            SecretRequestAnswer::Save {
                secret: "EXPIRED_CANARY_NEVER_STORED".into(),
            },
        ))
        .await
        .unwrap_err();
    assert_eq!(exp_err.reason, "already_answered");
    assert!(secrets.saved_ref(&thread_id, &exp_id).is_none());
    let lines = h.host.store().read_after(&thread_id, 0).unwrap();
    assert!(lines.iter().any(|l| matches!(
        &l.event,
        LogEvent::RequestResolved(r) if r.request_id == exp_id && r.outcome == RequestOutcome::Expired
    )));

    // 4. 24h TTL expiry on saved secretRef (zero sleeps).
    let ttl_id = open_wait_false(
        &h.host,
        &caller,
        secret_input(
            SecretRequestKindKnown::Secret,
            "TTL token",
            "ttl-req-1",
            None,
            None,
            30_000,
            Some(false),
        ),
    )
    .await;
    h.host
        .command(answer_frame(
            "ttl-ans",
            "ttl-ans-key",
            &thread_id,
            &ttl_id,
            SecretRequestAnswer::Save {
                secret: "TTL_CANARY_24H".into(),
            },
        ))
        .await
        .unwrap();
    let ttl_ref = secrets.saved_ref(&thread_id, &ttl_id).unwrap();
    let scope = h.host.secret_scope(&thread_id).unwrap();
    h.clock.fetch_add(SECRET_REF_TTL_MS + 1, Ordering::SeqCst);
    assert_eq!(
        secrets.consume(&ttl_ref, &scope).unwrap_err().reason,
        SecretRequestFailureReason::RefExpired
    );
    assert!(secrets.saved_ref(&thread_id, &ttl_id).is_none());

    // 5. Dropping a waiting handoff closes its open card cleanly with RequestOutcome::Cancel.
    let (host_c, caller_c) = (h.host.clone(), caller.clone());
    let dropped_wait = tokio::spawn(async move {
        host_c
            .mcp()
            .handoff_create(
                &caller_c,
                secret_input(
                    SecretRequestKindKnown::Secret,
                    "Dropped wait",
                    "drop-wait-1",
                    None,
                    None,
                    30_000,
                    Some(true),
                ),
            )
            .await
    });
    let drop_id = wait_for_open_secret(&h, &thread_id).await;
    dropped_wait.abort();
    assert!(dropped_wait.await.unwrap_err().is_cancelled());
    assert!(
        h.host
            .store()
            .fold(&thread_id)
            .unwrap()
            .open_requests
            .iter()
            .all(|r| r.request_id != drop_id)
    );

    // 6. Finishing the run closes any open secret request and refuses subsequent answers.
    let run_end_id = open_wait_false(
        &h.host,
        &caller,
        secret_input(
            SecretRequestKindKnown::Secret,
            "Run end token",
            "run-end-1",
            None,
            None,
            30_000,
            Some(false),
        ),
    )
    .await;
    let (mut live, _) = h.host.watch_thread(&thread_id);
    h.fake.finish_turn(&thread_id, "done");
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let ThreadLive::Line(line) = live.recv().await.unwrap()
                && matches!(line.event, LogEvent::RunFinished(_))
            {
                break;
            }
        }
    })
    .await
    .expect("run finished");
    assert!(
        h.host
            .store()
            .fold(&thread_id)
            .unwrap()
            .open_requests
            .is_empty()
    );
    let after_end = h
        .host
        .command(answer_frame(
            "after-end",
            "after-end-key",
            &thread_id,
            &run_end_id,
            SecretRequestAnswer::Save {
                secret: "AFTER_END_CANARY".into(),
            },
        ))
        .await
        .unwrap_err();
    assert_eq!(after_end.reason, "already_answered");
    assert!(secrets.saved_ref(&thread_id, &run_end_id).is_none());

    // 7. An open secret request on an idle thread (no active run) returns agent_stopped.
    let idle_req_id = RequestId::new("sec_idle_stopped");
    h.host
        .store()
        .append(
            &thread_id,
            vec![LogEvent::RequestOpened(RequestOpened {
                response_mode: None,
                restart_questions: None,
                resumed_after_restart: None,
                computer_use_app: None,
                opened_at: None,
                request_id: idle_req_id.clone(),
                run_id: None,
                item_id: None,
                kind: RequestKind::Secret,
                summary: "Idle secret".into(),
                context: Some("Run already stopped.".into()),
                options: None,
                recommended: None,
                item: None,
                origin: Some(RequestOrigin::Agent),
                expires_at: None,
                secret: Some(RequestSecret {
                    kind: SecretRequestKind::Secret,
                    label: "Idle secret".into(),
                    reason: "Run already stopped.".into(),
                    placeholder: None,
                    delivery: None,
                    site_origin: None,
                }),
                handoff: None,
                code_cell_approval: None,
            })],
        )
        .unwrap();
    let stopped_err = h
        .host
        .command(answer_frame(
            "idle-ans",
            "idle-ans-key",
            &thread_id,
            &idle_req_id,
            SecretRequestAnswer::Save {
                secret: "STOPPED_CANARY_NEVER_STORED".into(),
            },
        ))
        .await
        .unwrap_err();
    assert_eq!(stopped_err.reason, "agent_stopped");
    assert_eq!(stopped_err.code, AgentSurfaceErrorCode::Cancelled);
    assert!(secrets.saved_ref(&thread_id, &idle_req_id).is_none());

    h.host.shutdown().await;
}

/// Captures tracing events for the redaction canary check.
struct Capture(Arc<Mutex<String>>);

impl<S: tracing::Subscriber> Layer<S> for Capture {
    fn on_event(
        &self,
        event: &tracing::Event<'_>,
        _ctx: tracing_subscriber::layer::Context<'_, S>,
    ) {
        struct Fields(String);
        impl tracing::field::Visit for Fields {
            fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
                self.0.push_str(&format!(" {}={:?}", field.name(), value));
            }
        }
        let mut fields = Fields(String::new());
        event.record(&mut fields);
        let mut buf = self.0.lock().unwrap();
        buf.push_str(event.metadata().target());
        buf.push_str(&fields.0);
        buf.push('\n');
    }
}

#[tokio::test]
async fn canary_secret_values_never_leak_to_logs_thread_store_inbox_or_replies() {
    let logs = Arc::new(Mutex::new(String::new()));
    let subscriber = tracing_subscriber::registry().with(Capture(logs.clone()));
    goat2_host_testkit::keep_tracing_callsites_live();
    let _guard = tracing::subscriber::set_default(subscriber);

    let canaries = [
        "CANARY_S6_PLAIN_41982",
        "CANARY_S6_USER_77412",
        "CANARY_S6_PASS_88321",
        "CANARY_S6_REF_99201",
    ];
    let reader: Arc<dyn ReferenceReader> = Arc::new(StaticReader {
        provider: "1password".into(),
        reference: "op://Vault/Canary/token".into(),
        value: Ok(canaries[3].into()),
    });
    let h = setup(Some(reader)).await;
    let (thread_id, caller) = start_running_thread(&h, "canary-proof").await;
    let mut surfaces = Vec::new();

    let r1 = open_wait_false(
        &h.host,
        &caller,
        secret_input(
            SecretRequestKindKnown::Secret,
            "Plain secret",
            "canary-1",
            Some(ORIGIN),
            None,
            30_000,
            Some(false),
        ),
    )
    .await;
    let ok1 = h
        .host
        .command(answer_frame(
            "c1",
            "c1-key",
            &thread_id,
            &r1,
            SecretRequestAnswer::Save {
                secret: canaries[0].into(),
            },
        ))
        .await;
    surfaces.push(format!("{ok1:?}"));
    assert!(ok1.is_ok());

    let err_dup = h
        .host
        .command(answer_frame(
            "c2",
            "c1-key",
            &thread_id,
            &r1,
            SecretRequestAnswer::SaveLogin {
                username: canaries[1].into(),
                password: canaries[2].into(),
                authenticator_setup_key: None,
            },
        ))
        .await;
    surfaces.push(format!("{err_dup:?}"));
    assert!(err_dup.is_err());

    let r3 = open_wait_false(
        &h.host,
        &caller,
        secret_input(
            SecretRequestKindKnown::Secret,
            "Ref secret",
            "canary-3",
            None,
            None,
            30_000,
            Some(false),
        ),
    )
    .await;
    let ok3 = h
        .host
        .command(answer_frame(
            "c3",
            "c3-key",
            &thread_id,
            &r3,
            SecretRequestAnswer::Reference {
                reference: SecretReference {
                    provider: "1password".into(),
                    reference: "op://Vault/Canary/token".into(),
                },
            },
        ))
        .await;
    surfaces.push(format!("{ok3:?}"));
    assert!(ok3.is_ok());

    // Any thread on this host may read another (docs/lanes/MCP-T3.md section 1): an unrelated
    // thread's reads of this one must not carry a saved value either.
    let (_, reader) = start_running_thread(&h, "canary-reader").await;
    for view in [None, Some("activity"), Some("summary")] {
        let read = h
            .host
            .mcp()
            .thread_read(
                &reader,
                goat2_host::api::ThreadReadArgs {
                    thread_id: thread_id.clone(),
                    host: None,
                    before: None,
                    limit: Some(100),
                    view: view.map(str::to_owned),
                    tail: None,
                    after_position: None,
                    run_limit: None,
                    max_chars_per_item: None,
                },
            )
            .await;
        assert!(matches!(read, SurfaceResult::Ok { .. }), "{read:?}");
        surfaces.push(format!("{read:?}"));
    }

    let thread_log = std::fs::read_to_string(
        h.dir
            .path()
            .join("threads")
            .join(thread_id.as_str())
            .join("goat.jsonl"),
    )
    .unwrap();
    let card_json = serde_json::to_string(&h.host.store().card(&thread_id)).unwrap();
    let inbox_json = format!("{:?}", h.host.watch_inbox().map(|rx| rx.borrow().clone()));
    let captured_logs = logs.lock().unwrap().clone();

    for canary in canaries {
        assert!(
            !thread_log.contains(canary),
            "{canary} leaked to goat.jsonl"
        );
        assert!(!card_json.contains(canary), "{canary} leaked to ThreadCard");
        assert!(!inbox_json.contains(canary), "{canary} leaked to inbox");
        assert!(!captured_logs.contains(canary), "{canary} leaked to logs");
        for surface in &surfaces {
            assert!(!surface.contains(canary), "{canary} leaked to reply");
        }
    }

    h.host.shutdown().await;
}

#[tokio::test]
async fn p1_1_ended_runtime_run_rejects_answer_even_while_fold_active_run_remains() {
    use goat2_host::store::ThreadStore;

    // Regression for P1-1: if `fold.active_run_id` is still `Some(run_id)` (e.g. during
    // `finish_run` after clearing `runtime.active_run` and before `RunFinished` is appended),
    // `AnswerSecretRequest` MUST NOT fall back to `fold.active_run_id` and MUST return
    // `agent_stopped` without storing the secret.
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(AtomicI64::new(START_MS));
    let clock_fn = clock.clone();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let store = Arc::new(store);
    let fake = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    let mut opts = HostOptions::new(
        dir.path().to_path_buf(),
        1,
        "ui-token".into(),
        dir.path().display().to_string(),
    );
    opts.max_runs = Some(goat2_contracts::limits::MAX_CONCURRENT_RUNS);
    opts.pressure_sampler = Some(Arc::new(QuietMachine));
    opts.secret_clock = Some(Arc::new(move || clock_fn.load(Ordering::SeqCst)));
    let host = Host::open(
        opts,
        store.clone(),
        Arc::new(fake),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.start(&[]).await.unwrap();

    // Create a thread whose log has an active RunStarted + open RequestKind::Secret, while
    // `host` runtime has NO active run (matching the mid-`finish_run` window).
    let thread_id = ThreadId::new("thr_p1_1_fold_only");
    let run_id = goat2_contracts::RunId::new("run_p1_1");
    let req_id = RequestId::new("sec_p1_1");
    let card_example: goat2_contracts::ThreadCard = serde_json::from_str(include_str!(
        "../../goat2-contracts/tests/fixtures/thread_card/example.json"
    ))
    .unwrap();
    store
        .create(
            &thread_id,
            goat2_contracts::ThreadCreated {
                capability_ceiling: None,
                kind: ThreadKind::User,
                title: "P1-1".into(),
                project_id: None,
                bot_id: None,
                parent: None,
                launched_by: None,
                side_chat_of: None,
                forked_from: None,
                engine_ref: None,
                workspace: None,
                client_request_id: None,
                request_hash: None,
                engine: card_example.engine,
                follow_up_mode: goat2_contracts::FollowUpMode::Followup,
                bot_work_kind: None,
                google_workspace_connectors: None,
            },
        )
        .unwrap();
    store
        .append(
            &thread_id,
            vec![
                LogEvent::RunStarted(goat2_contracts::RunStarted {
                    run_id: run_id.clone(),
                    input_ids: Vec::new(),
                    generation: 1,
                    engine_ref: None,
                }),
                LogEvent::RequestOpened(RequestOpened {
                    response_mode: None,
                    restart_questions: None,
                    resumed_after_restart: None,
                    computer_use_app: None,
                    opened_at: None,
                    request_id: req_id.clone(),
                    run_id: None,
                    item_id: None,
                    kind: RequestKind::Secret,
                    summary: "Mid-finish secret".into(),
                    context: Some("Must not accept after runtime clears active_run.".into()),
                    options: None,
                    recommended: None,
                    item: None,
                    origin: Some(RequestOrigin::Agent),
                    expires_at: None,
                    secret: Some(RequestSecret {
                        kind: SecretRequestKind::Secret,
                        label: "Mid-finish secret".into(),
                        reason: "Must not accept after runtime clears active_run.".into(),
                        placeholder: None,
                        delivery: None,
                        site_origin: None,
                    }),
                    handoff: None,
                    code_cell_approval: None,
                }),
            ],
        )
        .unwrap();
    assert_eq!(
        store.fold(&thread_id).unwrap().active_run_id.as_ref(),
        Some(&run_id)
    );

    let err = host
        .command(answer_frame(
            "p1-1-ans",
            "p1-1-key",
            &thread_id,
            &req_id,
            SecretRequestAnswer::Save {
                secret: "P1_1_CANARY_NEVER_STORED".into(),
            },
        ))
        .await
        .unwrap_err();
    assert_eq!(err.reason, "agent_stopped");
    assert_eq!(err.code, AgentSurfaceErrorCode::Cancelled);
    assert!(
        host.secret_requests()
            .unwrap()
            .saved_ref(&thread_id, &req_id)
            .is_none()
    );

    host.shutdown().await;
}

#[tokio::test]
async fn p1_2_host_restart_closes_open_secret_cards_and_rejects_under_new_run() {
    // Regression for P1-2: an open `RequestKind::Secret` (opened with `run_id: None`) left behind
    // by a host restart must be closed during `settle_and_resume`, and must be refused even after
    // a subsequent run starts on the same thread.
    let dir = tempfile::tempdir().unwrap();
    let thread_id;
    let request_id;
    {
        let (store, _) = LaneAStore::open(dir.path()).unwrap();
        let fake = FakeEngine::new(FakeScript {
            auto_finish: false,
            ..FakeScript::default()
        });
        let mut opts = HostOptions::new(
            dir.path().to_path_buf(),
            1,
            "ui-token".into(),
            dir.path().display().to_string(),
        );
        opts.max_runs = Some(goat2_contracts::limits::MAX_CONCURRENT_RUNS);
        opts.pressure_sampler = Some(Arc::new(QuietMachine));
        let host = Host::open(
            opts,
            Arc::new(store),
            Arc::new(fake.clone()),
            StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        host.start(&[]).await.unwrap();
        let h1 = Harness {
            host: host.clone(),
            fake,
            clock: Arc::new(AtomicI64::new(START_MS)),
            dir: tempfile::tempdir().unwrap(),
        };
        let (tid, caller) = start_running_thread(&h1, "restart-secret").await;
        let rid = open_wait_false(
            &host,
            &caller,
            secret_input(
                SecretRequestKindKnown::Secret,
                "Pre-restart secret",
                "pre-restart-1",
                None,
                None,
                60_000,
                Some(false),
            ),
        )
        .await;
        assert_eq!(host.store().fold(&tid).unwrap().open_requests.len(), 1);
        thread_id = tid;
        request_id = rid;
        // Shutdown without finishing the run gracefully: simulate crash/restart with secret open.
        host.shutdown().await;
    }

    // Re-open store and host on the SAME data_dir (host generation 2).
    let (store2, report2) = LaneAStore::open(dir.path()).unwrap();
    let settled_ids: Vec<ThreadId> = report2
        .settled
        .iter()
        .map(|s| ThreadId::new(s.thread_id.clone()))
        .collect();
    let fake2 = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    let mut opts2 = HostOptions::new(
        dir.path().to_path_buf(),
        2,
        "ui-token".into(),
        dir.path().display().to_string(),
    );
    opts2.max_runs = Some(goat2_contracts::limits::MAX_CONCURRENT_RUNS);
    opts2.pressure_sampler = Some(Arc::new(QuietMachine));
    let host2 = Host::open(
        opts2,
        Arc::new(store2),
        Arc::new(fake2.clone()),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host2.start(&settled_ids).await.unwrap();

    // Pre-restart secret card is already closed on startup.
    assert!(
        host2
            .store()
            .fold(&thread_id)
            .unwrap()
            .open_requests
            .iter()
            .all(|r| r.request_id != request_id),
        "restart settlement must close open RequestKind::Secret"
    );
    let lines = host2.store().read_after(&thread_id, 0).unwrap();
    assert!(lines.iter().any(|l| matches!(
        &l.event,
        LogEvent::RequestResolved(r) if r.request_id == request_id && r.outcome == RequestOutcome::Cancel
    )));

    // Even after starting a brand-new active run on the same thread, answering the pre-restart
    // secret request is refused and stores nothing.
    let (mut live2, _) = host2.watch_thread(&thread_id);
    host2
        .command(ClientFrame::SendInput {
            machine: None,
            context_records: None,
            req_id: "post-restart-send".into(),
            client_request_id: "post-restart-input".into(),
            thread_id: thread_id.clone(),
            text: "new run after restart".into(),
            mode: goat2_contracts::InputMode::Followup,
            attachments: None,
            workspace_strategy: None,
            expected_pool_owner: None,
            model_override: None,
            quoted_message: None,
        })
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        if host2
            .store()
            .fold(&thread_id)
            .and_then(|f| f.active_run_id)
            .is_some()
        {
            return;
        }
        loop {
            if let ThreadLive::Line(line) = live2.recv().await.unwrap()
                && matches!(line.event, LogEvent::RunStarted(_))
            {
                return;
            }
        }
    })
    .await
    .expect("new run started after restart");

    let err = host2
        .command(answer_frame(
            "post-restart-ans",
            "post-restart-ans-key",
            &thread_id,
            &request_id,
            SecretRequestAnswer::Save {
                secret: "POST_RESTART_CANARY_NEVER_STORED".into(),
            },
        ))
        .await
        .unwrap_err();
    assert_eq!(err.reason, "already_answered");
    assert_eq!(err.code, AgentSurfaceErrorCode::Conflict);
    assert!(
        host2
            .secret_requests()
            .unwrap()
            .saved_ref(&thread_id, &request_id)
            .is_none()
    );

    host2.shutdown().await;
}

#[tokio::test]
async fn p1_3_handoff_create_expiry_on_wait_false_and_wait_true_retries() {
    let h = setup(None).await;
    let (thread_id, caller) = start_running_thread(&h, "p1-3-expiry").await;

    // 1. `wait: false` collection past `expires_at` closes the card as Expired and returns
    // `status: "timed_out"` instead of looping `NeedsHuman` forever.
    let exp_input = secret_input(
        SecretRequestKindKnown::Secret,
        "Collect expired",
        "p1-3-wait-false",
        None,
        None,
        5_000,
        Some(false),
    );
    let exp_id = open_wait_false(&h.host, &caller, exp_input.clone()).await;
    h.clock.fetch_add(5_001, Ordering::SeqCst);
    match h.host.mcp().handoff_create(&caller, exp_input).await {
        SurfaceResult::Ok { value, .. } => assert_eq!(value["status"], "timed_out", "{value}"),
        other => panic!("expected timed_out on expired wait:false collect, got {other:?}"),
    }
    assert!(
        h.host
            .store()
            .fold(&thread_id)
            .unwrap()
            .open_requests
            .iter()
            .all(|r| r.request_id != exp_id),
        "expired wait:false collect must close the open card"
    );
    let lines = h.host.store().read_after(&thread_id, 0).unwrap();
    assert!(lines.iter().any(|l| matches!(
        &l.event,
        LogEvent::RequestResolved(r) if r.request_id == exp_id && r.outcome == RequestOutcome::Expired
    )));

    // 2. `wait: true` retry (`owns_card == false`) with a shorter retry timeout does NOT close
    // an unexpired original card when its own wait elapses.
    let open_id = open_wait_false(
        &h.host,
        &caller,
        secret_input(
            SecretRequestKindKnown::Secret,
            "Retry unexpired",
            "p1-3-retry-unexpired",
            None,
            None,
            30_000,
            Some(false),
        ),
    )
    .await;
    let short_retry = h
        .host
        .mcp()
        .handoff_create(
            &caller,
            secret_input(
                SecretRequestKindKnown::Secret,
                "Retry unexpired",
                "p1-3-retry-unexpired",
                None,
                None,
                15,
                Some(true),
            ),
        )
        .await;
    match short_retry {
        SurfaceResult::Ok { value, .. } => assert_eq!(value["status"], "timed_out", "{value}"),
        other => panic!("expected timed_out for short retry, got {other:?}"),
    }
    assert!(
        h.host
            .store()
            .fold(&thread_id)
            .unwrap()
            .open_requests
            .iter()
            .any(|r| r.request_id == open_id),
        "non-owning short retry timeout must leave unexpired card open"
    );
    // The still-open card can still be answered validly.
    h.host
        .command(answer_frame(
            "p1-3-still-open",
            "p1-3-still-open-key",
            &thread_id,
            &open_id,
            SecretRequestAnswer::Save {
                secret: "P1_3_STILL_ANSWERABLE_CANARY".into(),
            },
        ))
        .await
        .expect("unexpired card remained answerable after non-owning retry timed out");

    // 3. `wait: true` retry is bounded by `min(timeout_ms, remaining_until(opened.expires_at))`:
    // advancing the clock to 20ms before expiry bounds a 60s retry timeout to ~20ms.
    let _bounded_id = open_wait_false(
        &h.host,
        &caller,
        secret_input(
            SecretRequestKindKnown::Secret,
            "Bounded retry",
            "p1-3-bounded-retry",
            None,
            None,
            5_000,
            Some(false),
        ),
    )
    .await;
    h.clock.fetch_add(4_980, Ordering::SeqCst);
    let bounded = tokio::time::timeout(
        Duration::from_secs(2),
        h.host.mcp().handoff_create(
            &caller,
            secret_input(
                SecretRequestKindKnown::Secret,
                "Bounded retry",
                "p1-3-bounded-retry",
                None,
                None,
                60_000,
                Some(true),
            ),
        ),
    )
    .await
    .expect("retry wait was bounded by remaining time until expires_at, not full 60s");
    match bounded {
        SurfaceResult::Ok { value, .. } => assert_eq!(value["status"], "timed_out", "{value}"),
        other => panic!("expected timed_out for bounded retry, got {other:?}"),
    }

    h.host.shutdown().await;
}
