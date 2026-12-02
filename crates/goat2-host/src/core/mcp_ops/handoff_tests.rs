use goat2_contracts::{
    HandoffLocation, HandoffTarget, HandoffTargetId, HandoffTargetKnown, HandoffTitle, LogEvent,
    ModelSelection, RequestHandoff, RequestId, RequestKind, RequestOpened, RequestOutcome,
    RequestSecretDelivery, RequestSecretInput, RunId, RuntimeMode, SecretRequestKindKnown,
    ThreadKind,
};

use super::screen_tests::test_host;
use crate::api::{Caller, ErrorCode, HandoffWithdrawArgs, McpHost, SurfaceResult};
use crate::core::commands::{NewThread, create_thread};

#[tokio::test]
async fn handoff_create_opens_secret_request_and_withdraw_closes_it_cleanly() {
    let (_dir, host, thread_id, caller) = test_host();

    // Open a secret request with clientRequestId and wait: false.
    let created = host
        .handoff_create(
            &caller,
            RequestSecretInput {
                kind: Some(SecretRequestKindKnown::Login),
                label: "GitHub sign-in".into(),
                reason: "Sign in to check release status.".into(),
                placeholder: None,
                delivery: None,
                origin: Some("https://github.com/login?next=/org".into()),
                timeout_ms: Some(120_000),
                client_request_id: Some("gh-login-1".into()),
                wait: Some(false),
            },
        )
        .await;
    let handoff_id = match created {
        SurfaceResult::NeedsHuman { handoff, next, .. } => {
            assert_eq!(handoff.kind, "secret");
            assert_eq!(handoff.title, "GitHub sign-in");
            assert_eq!(handoff.state, "open");
            assert_eq!(handoff.target_path, "handoff.create");
            assert!(handoff.expires_at.is_some());
            assert_eq!(
                next.as_ref().map(|n| (n.after.as_str(), n.path.as_str())),
                Some(("input", "handoff.create"))
            );
            handoff.handoff_id
        }
        other => panic!("expected needs_human, got {other:?}"),
    };

    // Thread fold holds the open value-free secret request with normalized origin.
    let fold = host.inner.store.fold(&thread_id).unwrap();
    assert_eq!(fold.open_requests.len(), 1);
    let opened = &fold.open_requests[0];
    assert_eq!(opened.request_id.as_str(), handoff_id);
    assert_eq!(opened.kind, RequestKind::Secret);
    let secret = opened.secret.as_ref().expect("secret metadata present");
    assert_eq!(secret.site_origin.as_deref(), Some("https://github.com"));

    // Repeating with the same clientRequestId and matching args returns the same open request
    // without duplicating.
    let repeat = host
        .handoff_create(
            &caller,
            RequestSecretInput {
                kind: Some(SecretRequestKindKnown::Login),
                label: "GitHub sign-in".into(),
                reason: "Sign in to check release status.".into(),
                placeholder: None,
                delivery: None,
                origin: Some("https://github.com".into()),
                timeout_ms: Some(120_000),
                client_request_id: Some("gh-login-1".into()),
                wait: Some(false),
            },
        )
        .await;
    match repeat {
        SurfaceResult::NeedsHuman { handoff, .. } => {
            assert_eq!(handoff.handoff_id, handoff_id);
        }
        other => panic!("expected deduplicated needs_human, got {other:?}"),
    }
    assert_eq!(
        host.inner
            .store
            .fold(&thread_id)
            .unwrap()
            .open_requests
            .len(),
        1
    );

    // Repeating with the same clientRequestId but different arguments while open returns
    // Conflict / idempotency_mismatch.
    let open_mismatch = host
        .handoff_create(
            &caller,
            RequestSecretInput {
                kind: Some(SecretRequestKindKnown::Login),
                label: "Different secret label".into(),
                reason: "Sign in to check release status.".into(),
                placeholder: None,
                delivery: None,
                origin: Some("https://github.com".into()),
                timeout_ms: Some(120_000),
                client_request_id: Some("gh-login-1".into()),
                wait: Some(false),
            },
        )
        .await;
    match open_mismatch {
        SurfaceResult::Error { error } => {
            assert_eq!(error.code, ErrorCode::Conflict);
            assert_eq!(error.reason, "idempotency_mismatch");
        }
        other => panic!("expected idempotency_mismatch on open mismatch, got {other:?}"),
    }

    // Another thread cannot withdraw this thread's open handoff.
    let other_card = create_thread(
        &host,
        None,
        NewThread {
            project_id: None,
            kind: ThreadKind::User,
            side_chat_of: None,
            title: "Other thread".into(),
            bot_id: None,
            parent: None,
            launched_by: None,
            engine: goat2_contracts::EngineConfig {
                provider_instance_id: "codex".into(),
                model_selection: ModelSelection {
                    instance_id: "codex".into(),
                    model: "gpt-5.3-codex".into(),
                    options: None,
                },
                runtime_mode: RuntimeMode::ApprovalRequired,
                cwd: host.inner.opts.default_cwd.clone(),
            },
        },
    )
    .unwrap();
    let other_run = RunId::new("run_other_1");
    host.runtime_update(&other_card.id, |rt| {
        rt.kind = Some(ThreadKind::User);
        rt.active_run = Some(other_run.clone());
        rt.session_alive = true;
        rt.process_generation = 1;
    });
    let other_caller = Caller {
        process_generation: 1,
        thread_id: other_card.id.clone(),
        run_id: other_run,
        kind: ThreadKind::User,
    };
    let cross_thread = host
        .handoff_withdraw(
            &other_caller,
            HandoffWithdrawArgs {
                handoff_id: handoff_id.clone(),
            },
        )
        .await;
    match cross_thread {
        SurfaceResult::Error { error } => {
            assert_eq!(error.code, ErrorCode::NotFound);
            assert_eq!(error.reason, "not_found");
        }
        other => panic!("expected not_found on cross-thread withdraw, got {other:?}"),
    }
    assert_eq!(
        host.inner
            .store
            .fold(&thread_id)
            .unwrap()
            .open_requests
            .len(),
        1
    );

    // Withdrawing closes the open request with RequestOutcome::Withdrawn.
    let withdrawn = host
        .handoff_withdraw(
            &caller,
            HandoffWithdrawArgs {
                handoff_id: handoff_id.clone(),
            },
        )
        .await;
    match withdrawn {
        SurfaceResult::Ok { value, .. } => {
            assert_eq!(value["handoff"]["handoffId"], handoff_id);
            assert_eq!(value["handoff"]["kind"], "secret");
            assert_eq!(value["handoff"]["state"], "cancelled");
            assert_eq!(value["handoff"]["targetPath"], "handoff.create");
        }
        other => panic!("expected ok withdrawal, got {other:?}"),
    }
    assert!(
        host.inner
            .store
            .fold(&thread_id)
            .unwrap()
            .open_requests
            .is_empty()
    );

    // Second withdrawal fails with Conflict (matching v1 Handoffs.withdraw).
    let again = host
        .handoff_withdraw(
            &caller,
            HandoffWithdrawArgs {
                handoff_id: handoff_id.clone(),
            },
        )
        .await;
    match again {
        SurfaceResult::Error { error } => {
            assert_eq!(error.code, ErrorCode::Conflict);
            assert_eq!(error.reason, "conflict");
        }
        other => panic!("expected conflict on second withdraw, got {other:?}"),
    }

    // Repeating handoff.create with the withdrawn clientRequestId and mismatched args fails
    // with Conflict / idempotency_mismatch.
    let resolved_mismatch = host
        .handoff_create(
            &caller,
            RequestSecretInput {
                kind: None,
                label: "GitHub sign-in".into(),
                reason: "Sign in to check release status.".into(),
                placeholder: None,
                delivery: None,
                origin: None,
                timeout_ms: None,
                client_request_id: Some("gh-login-1".into()),
                wait: Some(false),
            },
        )
        .await;
    match resolved_mismatch {
        SurfaceResult::Error { error } => {
            assert_eq!(error.code, ErrorCode::Conflict);
            assert_eq!(error.reason, "idempotency_mismatch");
        }
        other => panic!("expected idempotency_mismatch on resolved mismatch, got {other:?}"),
    }

    // Repeating handoff.create with the withdrawn clientRequestId and matching args reports
    // cancelled.
    let after = host
        .handoff_create(
            &caller,
            RequestSecretInput {
                kind: Some(SecretRequestKindKnown::Login),
                label: "GitHub sign-in".into(),
                reason: "Sign in to check release status.".into(),
                placeholder: None,
                delivery: None,
                origin: Some("https://github.com/login".into()),
                timeout_ms: None,
                client_request_id: Some("gh-login-1".into()),
                wait: Some(false),
            },
        )
        .await;
    match after {
        SurfaceResult::Ok { value, .. } => {
            assert_eq!(value["status"], "cancelled");
        }
        other => panic!("expected cancelled status, got {other:?}"),
    }

    // Verify the persisted log has RequestOpened(Secret) and RequestResolved(Withdrawn).
    let lines = host.inner.store.read_after(&thread_id, 0).unwrap();
    assert!(lines.iter().any(|l| matches!(
        &l.event,
        LogEvent::RequestResolved(r)
            if r.request_id.as_str() == handoff_id && r.outcome == RequestOutcome::Withdrawn
    )));
}

#[tokio::test]
async fn handoff_validation_and_withdraw_guards_match_v1() {
    let (_dir, host, thread_id, caller) = test_host();

    // wait:false without clientRequestId is refused.
    let no_key = host
        .handoff_create(
            &caller,
            RequestSecretInput {
                kind: None,
                label: "Webhook secret".into(),
                reason: "Verify payloads.".into(),
                placeholder: None,
                delivery: None,
                origin: None,
                timeout_ms: None,
                client_request_id: None,
                wait: Some(false),
            },
        )
        .await;
    assert!(matches!(
        no_key,
        SurfaceResult::Error { error } if error.code == ErrorCode::InvalidRequest
    ));

    // Login without origin is refused.
    let login_no_origin = host
        .handoff_create(
            &caller,
            RequestSecretInput {
                kind: Some(SecretRequestKindKnown::Login),
                label: "Site login".into(),
                reason: "Sign in.".into(),
                placeholder: None,
                delivery: None,
                origin: None,
                timeout_ms: None,
                client_request_id: None,
                wait: None,
            },
        )
        .await;
    assert!(matches!(
        login_no_origin,
        SurfaceResult::Error { error } if error.code == ErrorCode::InvalidRequest
    ));

    // origin + delivery:file is refused.
    let origin_and_file = host
        .handoff_create(
            &caller,
            RequestSecretInput {
                kind: None,
                label: "Token".into(),
                reason: "Auth.".into(),
                placeholder: None,
                delivery: Some(RequestSecretDelivery::File),
                origin: Some("https://example.com".into()),
                timeout_ms: None,
                client_request_id: None,
                wait: None,
            },
        )
        .await;
    assert!(matches!(
        origin_and_file,
        SurfaceResult::Error { error } if error.code == ErrorCode::InvalidRequest
    ));

    // Non-http(s) origin is refused and never echoed in the error message.
    let canary = "ftp://CANARY-SECRET-NEVER-ECHO@example.com";
    let bad_origin = host
        .handoff_create(
            &caller,
            RequestSecretInput {
                kind: None,
                label: "Token".into(),
                reason: "Auth.".into(),
                placeholder: None,
                delivery: None,
                origin: Some(canary.into()),
                timeout_ms: None,
                client_request_id: None,
                wait: None,
            },
        )
        .await;
    match bad_origin {
        SurfaceResult::Error { error } => {
            assert_eq!(error.code, ErrorCode::InvalidRequest);
            assert!(!error.message.contains("CANARY-SECRET-NEVER-ECHO"));
        }
        other => panic!("expected invalid_request, got {other:?}"),
    }

    // Browser/desktop RequestKind::Handoff cannot be withdrawn via handoff.withdraw.
    let browser_handoff = RequestOpened {
        computer_use_app: None,
        opened_at: None,
        request_id: RequestId::new("ho_browser_1"),
        run_id: None,
        item_id: None,
        kind: RequestKind::Handoff,
        summary: "Finish sign-in".into(),
        context: None,
        options: None,
        recommended: None,
        item: None,
        origin: None,
        expires_at: None,
        secret: None,
        handoff: Some(RequestHandoff {
            target: HandoffTarget::Known(HandoffTargetKnown::Browser {
                tab_id: HandoffTargetId::parse("tab-1").unwrap(),
            }),
            title: HandoffTitle::parse("Finish a step in Sign in").unwrap(),
            location: HandoffLocation::parse("The agent's browser tab").unwrap(),
        }),
        code_cell_approval: None,
    };
    host.append(&thread_id, vec![LogEvent::RequestOpened(browser_handoff)])
        .unwrap();
    let refused_browser = host
        .handoff_withdraw(
            &caller,
            HandoffWithdrawArgs {
                handoff_id: "ho_browser_1".into(),
            },
        )
        .await;
    assert!(matches!(
        refused_browser,
        SurfaceResult::Error { error }
            if error.code == ErrorCode::InvalidRequest && error.reason == "invalid_request"
    ));

    // Unknown handoffId returns NotFound.
    let missing = host
        .handoff_withdraw(
            &caller,
            HandoffWithdrawArgs {
                handoff_id: "sec_missing".into(),
            },
        )
        .await;
    assert!(matches!(
        missing,
        SurfaceResult::Error { error }
            if error.code == ErrorCode::NotFound && error.reason == "not_found"
    ));
}
