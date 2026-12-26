//! Regression tests for VULN-2 P1-1: approval option validation and sensitive CUA Accept-only enforcement.

use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::{
    ApprovalDecision, ApprovalOption, ClientFrame, ComputerUseApp, ItemCompleted, ItemId, LogEvent,
    ModelSelection, ProviderRequestKind, RequestId, RequestKind, RequestOpened, RequestOrigin,
    RequestOutcome, RunId, RuntimeMode, ThreadId, ThreadKind, TurnItem, TurnItemBody,
    TurnItemStatus,
};
use goat2_host_api::Reason;
use goat2_host_ports::api::WsHost;

use crate::core::actor::SESSION_REQUEST_ITEM_PREFIX;
use crate::core::commands::{NewThread, create_thread};
use crate::core::{Host, HostOptions};
use crate::engine::fake::{FakeCall, FakeEngine, FakeScript, assistant_item};
use crate::engine::{EngineEvent, TurnOutcome};
use crate::stall::StallRecorder;
use crate::store::{LaneAStore, ThreadStore};

fn setup() -> (tempfile::TempDir, Host, Arc<FakeEngine>, ThreadId) {
    let dir = tempfile::tempdir().unwrap();
    let store: Arc<dyn ThreadStore> = Arc::new(LaneAStore::open(dir.path()).unwrap().0);
    let opts = HostOptions::new(
        dir.path().to_path_buf(),
        1,
        "ui-cred".into(),
        dir.path().display().to_string(),
    );
    let fake = Arc::new(FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    }));
    let stall = StallRecorder::open(dir.path()).unwrap();
    let host = Host::open(opts, store, fake.clone(), stall).unwrap();
    let card = create_thread(
        &host,
        None,
        NewThread {
            project_id: None,
            kind: ThreadKind::User,
            side_chat_of: None,
            title: "Approval option tests".into(),
            bot_id: None,
            parent: None,
            launched_by: None,
            engine: goat2_contracts::EngineConfig {
                additional_workspace_roots: None,
                provider_instance_id: "codex".into(),
                model_selection: ModelSelection {
                    instance_id: "codex".into(),
                    model: "gpt-5.3-codex".into(),
                    options: None,
                },
                runtime_mode: RuntimeMode::ApprovalRequired,
                cwd: dir.path().display().to_string(),
                interaction_mode: None,
            },
            bot_work_kind: None,
        },
    )
    .unwrap();
    (dir, host, fake, card.id)
}

fn opt(decision: ApprovalDecision, label: &str) -> ApprovalOption {
    ApprovalOption {
        decision,
        label: label.to_owned(),
        warning: None,
    }
}

fn approval_item(
    thread: &ThreadId,
    item_id: &ItemId,
    turn_id: &str,
    options: Option<Vec<ApprovalOption>>,
) -> TurnItem {
    let mut item = assistant_item(thread, item_id, turn_id, "");
    item.status = TurnItemStatus::Waiting;
    item.body = TurnItemBody::ApprovalRequest {
        request_id: RequestId::new("native-req"),
        request_kind: ProviderRequestKind::Command,
        prompt: Some("Run command?".into()),
        reason: None,
        options,
        exact: false,
    };
    item
}

async fn eventually(label: &str, mut pred: impl FnMut() -> bool) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while !pred() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for {label}"
        );
        // discipline-allow: test-fixed-sleep bounded poll interval inside eventually() helper; no child process or deadline under test
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

async fn start_turn(host: &Host, fake: &FakeEngine, thread: &ThreadId, key: &str) -> String {
    host.command(ClientFrame::SendInput {
        machine: None,
        req_id: format!("send-{key}"),
        client_request_id: format!("send-{key}"),
        thread_id: thread.clone(),
        text: format!("go {key}"),
        attachments: None,
        mode: goat2_contracts::InputMode::Followup,
        context_records: None,
        expected_pool_owner: None,
        workspace_strategy: None,
        model_override: None,
        quoted_message: None,
    })
    .await
    .unwrap();
    eventually("active turn", || fake.active_turn(thread).is_some()).await;
    fake.active_turn(thread).unwrap()
}

fn open_approval(host: &Host, thread: &ThreadId) -> Option<RequestOpened> {
    host.inner
        .store
        .fold(thread)?
        .open_requests
        .into_iter()
        .find(|r| r.kind == RequestKind::Approval)
}

async fn resolve(
    host: &Host,
    thread: &ThreadId,
    request_id: &RequestId,
    outcome: RequestOutcome,
    key: &str,
) -> goat2_host_api::CommandReply {
    host.command(ClientFrame::ResolveRequest {
        machine: None,
        req_id: format!("res-{key}"),
        client_request_id: format!("res-{key}"),
        thread_id: thread.clone(),
        request_id: request_id.clone(),
        outcome,
        text: None,
        answers: None,
        option_id: None,
    })
    .await
}

fn answer_calls(fake: &FakeEngine, thread: &ThreadId, key: &str) -> Vec<RequestOutcome> {
    fake.calls()
        .into_iter()
        .filter_map(|c| match c {
            FakeCall::Answer {
                thread_id,
                key: k,
                outcome,
                ..
            } if thread_id == *thread && k == key => Some(outcome),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn engine_approval_item_completed_rejects_unoffered_accept_for_session() {
    let (_dir, host, fake, thread) = setup();
    let turn = start_turn(&host, &fake, &thread, "1").await;
    let item = approval_item(
        &thread,
        &ItemId::new("approval:once-only"),
        &turn,
        Some(vec![
            opt(ApprovalDecision::Accept, "Allow"),
            opt(ApprovalDecision::Decline, "Decline"),
        ]),
    );
    assert!(fake.emit(
        &thread,
        EngineEvent::RequestOpened {
            turn_id: turn.clone(),
            key: "k-once".into(),
            item_id: Some(item.id.clone()),
            kind: RequestKind::Approval,
            summary: "Run once-only command?".into(),
            item: Some(Box::new(item)),
        },
    ));
    eventually("approval open", || open_approval(&host, &thread).is_some()).await;
    let req = open_approval(&host, &thread).unwrap();
    assert!(req.item.is_none());
    assert!(req.item_id.is_some());

    let err = resolve(
        &host,
        &thread,
        &req.request_id,
        RequestOutcome::AcceptForSession,
        "bad-session",
    )
    .await
    .expect_err("AcceptForSession must be rejected when not in linked ItemCompleted options");
    assert_eq!(err.reason, Reason::InvalidRequest.as_str());
    assert!(
        answer_calls(&fake, &thread, "k-once").is_empty(),
        "rejected outcome must not be forwarded to the engine"
    );
    assert!(
        open_approval(&host, &thread).is_some(),
        "request must remain open after rejected resolution"
    );

    resolve(
        &host,
        &thread,
        &req.request_id,
        RequestOutcome::Accept,
        "ok-accept",
    )
    .await
    .expect("offered Accept must succeed");
    assert_eq!(
        answer_calls(&fake, &thread, "k-once"),
        vec![RequestOutcome::Accept]
    );
}

#[tokio::test]
async fn engine_approval_item_completed_enforces_exact_offered_options() {
    let (_dir, host, fake, thread) = setup();
    let turn = start_turn(&host, &fake, &thread, "2").await;

    // 1. Notice-only card offering only Decline rejects both Accept and AcceptForSession.
    let decline_only = approval_item(
        &thread,
        &ItemId::new("approval:decline-only"),
        &turn,
        Some(vec![opt(ApprovalDecision::Decline, "Dismiss")]),
    );
    assert!(fake.emit(
        &thread,
        EngineEvent::RequestOpened {
            turn_id: turn.clone(),
            key: "k-notice".into(),
            item_id: Some(decline_only.id.clone()),
            kind: RequestKind::Approval,
            summary: "Hook notice".into(),
            item: Some(Box::new(decline_only)),
        },
    ));
    eventually("notice open", || open_approval(&host, &thread).is_some()).await;
    let notice = open_approval(&host, &thread).unwrap();
    for (idx, bad) in [RequestOutcome::Accept, RequestOutcome::AcceptForSession]
        .into_iter()
        .enumerate()
    {
        let err = resolve(
            &host,
            &thread,
            &notice.request_id,
            bad,
            &format!("bad-notice-{idx}"),
        )
        .await
        .expect_err("unoffered decision must be rejected");
        assert_eq!(err.reason, Reason::InvalidRequest.as_str());
    }
    assert!(answer_calls(&fake, &thread, "k-notice").is_empty());
    resolve(
        &host,
        &thread,
        &notice.request_id,
        RequestOutcome::Cancel,
        "cancel-notice",
    )
    .await
    .expect("Cancel must remain allowed");

    // 2. Card explicitly offering AcceptForSession allows AcceptForSession.
    let with_session = approval_item(
        &thread,
        &ItemId::new("approval:session-ok"),
        &turn,
        Some(vec![
            opt(ApprovalDecision::Accept, "Allow"),
            opt(ApprovalDecision::AcceptForSession, "Allow for session"),
            opt(ApprovalDecision::Decline, "Decline"),
        ]),
    );
    assert!(fake.emit(
        &thread,
        EngineEvent::RequestOpened {
            turn_id: turn.clone(),
            key: "k-sess".into(),
            item_id: Some(with_session.id.clone()),
            kind: RequestKind::Approval,
            summary: "Run session-capable command?".into(),
            item: Some(Box::new(with_session)),
        },
    ));
    eventually("session approval open", || {
        open_approval(&host, &thread).is_some()
    })
    .await;
    let sess = open_approval(&host, &thread).unwrap();
    resolve(
        &host,
        &thread,
        &sess.request_id,
        RequestOutcome::AcceptForSession,
        "ok-sess",
    )
    .await
    .expect("explicitly offered AcceptForSession must succeed");
    assert_eq!(
        answer_calls(&fake, &thread, "k-sess"),
        vec![RequestOutcome::AcceptForSession]
    );
}

#[tokio::test]
async fn approval_missing_item_or_options_none_fails_closed() {
    let (_dir, host, fake, thread) = setup();
    let turn = start_turn(&host, &fake, &thread, "3").await;

    // A1. Engine-native ItemCompleted with options: None (origin: None) denotes the standard
    //     option set (Codex/Claude/Pi), so AcceptForSession remains permitted.
    let none_opts = approval_item(&thread, &ItemId::new("approval:none-opts"), &turn, None);
    assert!(fake.emit(
        &thread,
        EngineEvent::RequestOpened {
            turn_id: turn.clone(),
            key: "k-none-opts".into(),
            item_id: Some(none_opts.id.clone()),
            kind: RequestKind::Approval,
            summary: "Confirm?".into(),
            item: Some(Box::new(none_opts)),
        },
    ));
    eventually("none-opts open", || open_approval(&host, &thread).is_some()).await;
    let req = open_approval(&host, &thread).unwrap();
    resolve(
        &host,
        &thread,
        &req.request_id,
        RequestOutcome::AcceptForSession,
        "none-opts-sess",
    )
    .await
    .expect("engine-native options: None permits standard AcceptForSession");
    assert_eq!(
        answer_calls(&fake, &thread, "k-none-opts"),
        vec![RequestOutcome::AcceptForSession]
    );

    // A2. Host-origin ApprovalRequest (origin: Some(Engine)) with options: None fails closed on
    //     AcceptForSession while still permitting Accept.
    let host_none_id = RequestId::new("host-none-opts-1");
    let host_none_item = approval_item(&thread, &ItemId::new("host-none-item"), &turn, None);
    host.append(
        &thread,
        vec![LogEvent::RequestOpened(RequestOpened {
            origin: Some(RequestOrigin::Engine),
            item: Some(Box::new(host_none_item)),
            ..RequestOpened::new(
                host_none_id.clone(),
                None,
                RequestKind::Approval,
                "Host approval with omitted options".into(),
            )
        })],
    )
    .unwrap();
    let err = resolve(
        &host,
        &thread,
        &host_none_id,
        RequestOutcome::AcceptForSession,
        "host-none-opts-sess",
    )
    .await
    .expect_err("host-origin options: None must fail closed on AcceptForSession");
    assert_eq!(err.reason, Reason::InvalidRequest.as_str());
    resolve(
        &host,
        &thread,
        &host_none_id,
        RequestOutcome::Accept,
        "host-none-opts-acc",
    )
    .await
    .expect("host-origin options: None still permits Accept");

    // B. Non-synthetic item_id with missing ItemCompleted rejects BOTH Accept and AcceptForSession.
    assert!(fake.emit(
        &thread,
        EngineEvent::RequestOpened {
            turn_id: turn.clone(),
            key: "k-missing-item".into(),
            item_id: Some(ItemId::new("approval:missing-card")),
            kind: RequestKind::Approval,
            summary: "Missing card".into(),
            item: None,
        },
    ));
    eventually("missing-item open", || {
        open_approval(&host, &thread).is_some()
    })
    .await;
    let missing = open_approval(&host, &thread).unwrap();
    for (idx, bad) in [RequestOutcome::Accept, RequestOutcome::AcceptForSession]
        .into_iter()
        .enumerate()
    {
        let err = resolve(
            &host,
            &thread,
            &missing.request_id,
            bad,
            &format!("missing-bad-{idx}"),
        )
        .await
        .expect_err("missing ItemCompleted for non-synthetic item_id must fail closed");
        assert_eq!(err.reason, Reason::InvalidRequest.as_str());
    }
    assert!(answer_calls(&fake, &thread, "k-missing-item").is_empty());
    resolve(
        &host,
        &thread,
        &missing.request_id,
        RequestOutcome::Cancel,
        "missing-cancel",
    )
    .await
    .expect("Cancel allowed on missing card");

    // C. Stripped SessionRequestOpened (engine-session: item_id, item: None) rejects Accept & AcceptForSession.
    let stripped_id = RequestId::new("req-stripped-session");
    host.append(
        &thread,
        vec![LogEvent::RequestOpened(RequestOpened {
            item_id: Some(ItemId::new(format!(
                "{SESSION_REQUEST_ITEM_PREFIX}{stripped_id}"
            ))),
            ..RequestOpened::new(
                stripped_id.clone(),
                None,
                RequestKind::Approval,
                "Oversized session approval".into(),
            )
        })],
    )
    .unwrap();
    for (idx, bad) in [RequestOutcome::Accept, RequestOutcome::AcceptForSession]
        .into_iter()
        .enumerate()
    {
        let err = resolve(
            &host,
            &thread,
            &stripped_id,
            bad,
            &format!("stripped-bad-{idx}"),
        )
        .await
        .expect_err("stripped SessionRequestOpened must fail closed");
        assert_eq!(err.reason, Reason::InvalidRequest.as_str());
    }
    resolve(
        &host,
        &thread,
        &stripped_id,
        RequestOutcome::Cancel,
        "stripped-cancel",
    )
    .await
    .expect("Cancel allowed on stripped session approval");
}

#[tokio::test]
async fn reused_item_id_across_runs_checks_current_run_options() {
    let (_dir, host, fake, thread) = setup();
    let reused = ItemId::new("acp-turn-s-1:permission:1");

    // Run 1 offers AcceptForSession.
    let turn1 = start_turn(&host, &fake, &thread, "r1").await;
    let item1 = approval_item(
        &thread,
        &reused,
        &turn1,
        Some(vec![
            opt(ApprovalDecision::Accept, "Allow"),
            opt(ApprovalDecision::AcceptForSession, "Allow for session"),
            opt(ApprovalDecision::Decline, "Decline"),
        ]),
    );
    assert!(fake.emit(
        &thread,
        EngineEvent::RequestOpened {
            turn_id: turn1.clone(),
            key: "k-r1".into(),
            item_id: Some(reused.clone()),
            kind: RequestKind::Approval,
            summary: "Run 1 approval".into(),
            item: Some(Box::new(item1)),
        },
    ));
    eventually("r1 open", || open_approval(&host, &thread).is_some()).await;
    let r1 = open_approval(&host, &thread).unwrap();
    resolve(
        &host,
        &thread,
        &r1.request_id,
        RequestOutcome::AcceptForSession,
        "r1-sess",
    )
    .await
    .unwrap();
    assert!(fake.emit(
        &thread,
        EngineEvent::TurnFinished {
            turn_id: turn1,
            outcome: TurnOutcome::Done,
        },
    ));
    eventually("r1 finished", || fake.active_turn(&thread).is_none()).await;

    // Run 2 reuses the same item_id but offers ONLY Accept + Decline.
    let turn2 = start_turn(&host, &fake, &thread, "r2").await;
    let item2 = approval_item(
        &thread,
        &reused,
        &turn2,
        Some(vec![
            opt(ApprovalDecision::Accept, "Allow"),
            opt(ApprovalDecision::Decline, "Decline"),
        ]),
    );
    assert!(fake.emit(
        &thread,
        EngineEvent::RequestOpened {
            turn_id: turn2.clone(),
            key: "k-r2".into(),
            item_id: Some(reused),
            kind: RequestKind::Approval,
            summary: "Run 2 approval".into(),
            item: Some(Box::new(item2)),
        },
    ));
    eventually("r2 open", || open_approval(&host, &thread).is_some()).await;
    let r2 = open_approval(&host, &thread).unwrap();
    let err = resolve(
        &host,
        &thread,
        &r2.request_id,
        RequestOutcome::AcceptForSession,
        "r2-bad-sess",
    )
    .await
    .expect_err("reused item_id must validate against Run 2's ItemCompleted, not Run 1's");
    assert_eq!(err.reason, Reason::InvalidRequest.as_str());
    assert!(answer_calls(&fake, &thread, "k-r2").is_empty());
}

#[tokio::test]
async fn sensitive_cua_and_inline_approvals_enforce_accept_only_while_per_app_cua_allows_session() {
    let (_dir, host, _fake, thread) = setup();
    let run = RunId::new("run_cua_1");

    // 1. Sensitive CUA: foreground_card (inline item with [Accept, Decline]).
    let (fg_opened, _) = crate::cua::desk::foreground_card(
        &thread,
        &run,
        crate::cua::desk::foreground_request_id(&thread, &run),
        "click",
        None,
        None,
    );
    let fg_id = fg_opened.request_id.clone();
    host.append(&thread, vec![LogEvent::RequestOpened(fg_opened)])
        .unwrap();
    let err = resolve(
        &host,
        &thread,
        &fg_id,
        RequestOutcome::AcceptForSession,
        "fg-sess",
    )
    .await
    .expect_err("foreground CUA card must reject AcceptForSession");
    assert_eq!(err.reason, Reason::InvalidRequest.as_str());
    resolve(&host, &thread, &fg_id, RequestOutcome::Accept, "fg-ok")
        .await
        .expect("foreground CUA card must accept Accept");

    // 2. Sensitive CUA: permissions request (item: None, item_id: None).
    let perm_id = crate::cua::desk::permission_request_id(&thread, &run);
    host.append(
        &thread,
        vec![LogEvent::RequestOpened(RequestOpened {
            origin: Some(RequestOrigin::Engine),
            ..RequestOpened::new(
                perm_id.clone(),
                Some(run.clone()),
                RequestKind::Approval,
                "Allow computer use permissions".into(),
            )
        })],
    )
    .unwrap();
    let err = resolve(
        &host,
        &thread,
        &perm_id,
        RequestOutcome::AcceptForSession,
        "perm-sess",
    )
    .await
    .expect_err("CUA permissions request must reject AcceptForSession");
    assert_eq!(err.reason, Reason::InvalidRequest.as_str());
    resolve(&host, &thread, &perm_id, RequestOutcome::Accept, "perm-ok")
        .await
        .expect("CUA permissions request must accept Accept");

    // 3. Sensitive CUA: resume request (item: None, item_id: None).
    let resume_id = crate::cua::desk::resume_request_id(&thread, &run, 1_700_000_000_000);
    host.append(
        &thread,
        vec![LogEvent::RequestOpened(RequestOpened {
            origin: Some(RequestOrigin::Engine),
            ..RequestOpened::new(
                resume_id.clone(),
                Some(run.clone()),
                RequestKind::Approval,
                "Paused, you used the screen".into(),
            )
        })],
    )
    .unwrap();
    let err = resolve(
        &host,
        &thread,
        &resume_id,
        RequestOutcome::AcceptForSession,
        "resume-sess",
    )
    .await
    .expect_err("CUA resume request must reject AcceptForSession");
    assert_eq!(err.reason, Reason::InvalidRequest.as_str());
    resolve(
        &host,
        &thread,
        &resume_id,
        RequestOutcome::Accept,
        "resume-ok",
    )
    .await
    .expect("CUA resume request must accept Accept");

    // 4. Sensitive CUA: ephemeral PID app approval must reject AcceptForSession.
    let eph_app = "pid 4242";
    let eph_id = crate::cua::desk::request_id(&thread, &run, eph_app);
    host.append(
        &thread,
        vec![LogEvent::RequestOpened(RequestOpened {
            origin: Some(RequestOrigin::Engine),
            computer_use_app: Some(ComputerUseApp {
                app: eph_app.to_owned(),
            }),
            ..RequestOpened::new(
                eph_id.clone(),
                Some(run.clone()),
                RequestKind::Approval,
                "Allow GOAT to use pid 4242?".into(),
            )
        })],
    )
    .unwrap();
    let err = resolve(
        &host,
        &thread,
        &eph_id,
        RequestOutcome::AcceptForSession,
        "eph-sess",
    )
    .await
    .expect_err("ephemeral PID CUA card must reject AcceptForSession");
    assert_eq!(err.reason, Reason::InvalidRequest.as_str());
    resolve(&host, &thread, &eph_id, RequestOutcome::Accept, "eph-ok")
        .await
        .expect("ephemeral PID CUA card must accept Accept");

    // 5. Valid non-code-cell, non-ephemeral per-app CUA card STILL allows AcceptForSession.
    let app = "com.apple.TextEdit";
    let app_id = crate::cua::desk::request_id(&thread, &run, app);
    host.append(
        &thread,
        vec![LogEvent::RequestOpened(RequestOpened {
            origin: Some(RequestOrigin::Engine),
            computer_use_app: Some(ComputerUseApp {
                app: app.to_owned(),
            }),
            ..RequestOpened::new(
                app_id.clone(),
                Some(run.clone()),
                RequestKind::Approval,
                "Allow GOAT to use TextEdit?".into(),
            )
        })],
    )
    .unwrap();
    resolve(
        &host,
        &thread,
        &app_id,
        RequestOutcome::AcceptForSession,
        "app-sess-ok",
    )
    .await
    .expect("valid per-app CUA card must continue allowing AcceptForSession");

    // 6. Inline approval item (e.g. non-person grant / control gate) with [Accept, Decline] rejects AcceptForSession.
    let inline_id = RequestId::new("grant_inline_once");
    let inline_item = approval_item(
        &thread,
        &ItemId::new(inline_id.to_string()),
        "t",
        Some(vec![
            opt(ApprovalDecision::Accept, "Approve"),
            opt(ApprovalDecision::Decline, "Decline"),
        ]),
    );
    host.append(
        &thread,
        vec![LogEvent::RequestOpened(RequestOpened {
            origin: Some(RequestOrigin::Engine),
            item: Some(Box::new(inline_item)),
            ..RequestOpened::new(
                inline_id.clone(),
                Some(run.clone()),
                RequestKind::Approval,
                "Allow once-only grant?".into(),
            )
        })],
    )
    .unwrap();
    let err = resolve(
        &host,
        &thread,
        &inline_id,
        RequestOutcome::AcceptForSession,
        "inline-sess",
    )
    .await
    .expect_err("inline approval without AcceptForSession option must reject AcceptForSession");
    assert_eq!(err.reason, Reason::InvalidRequest.as_str());
    resolve(
        &host,
        &thread,
        &inline_id,
        RequestOutcome::Accept,
        "inline-ok",
    )
    .await
    .expect("inline approval must accept Accept");

    // 7. Non-ApprovalRequest ItemCompleted body linked by item_id fails closed on Accept & AcceptForSession.
    let bad_item_id = ItemId::new("assistant-not-approval");
    let wrong_item = assistant_item(&thread, &bad_item_id, "t", "hello");
    let bad_req_id = RequestId::new("req-wrong-body");
    host.append(
        &thread,
        vec![
            LogEvent::ItemCompleted(Box::new(ItemCompleted::new(run.clone(), wrong_item, None))),
            LogEvent::RequestOpened(RequestOpened {
                item_id: Some(bad_item_id),
                ..RequestOpened::new(
                    bad_req_id.clone(),
                    Some(run),
                    RequestKind::Approval,
                    "Mismatched item body".into(),
                )
            }),
        ],
    )
    .unwrap();
    for (idx, bad) in [RequestOutcome::Accept, RequestOutcome::AcceptForSession]
        .into_iter()
        .enumerate()
    {
        let err = resolve(
            &host,
            &thread,
            &bad_req_id,
            bad,
            &format!("wrong-body-bad-{idx}"),
        )
        .await
        .expect_err("non-ApprovalRequest item body must fail closed");
        assert_eq!(err.reason, Reason::InvalidRequest.as_str());
    }
}

/// A runless request the engine raised with no card and no item id takes Accept or Decline, as one
/// inside a run does, never a session grant. A card the engine named but did not send, and one the
/// host left out for its size, still take no grant: what they offered is not known.
#[tokio::test]
async fn runless_approval_takes_accept_only_when_the_engine_named_no_card() {
    let (_dir, host, fake, thread) = setup();
    start_turn(&host, &fake, &thread, "runless").await;
    let raise = |key: &str, item_id: Option<ItemId>, item: Option<TurnItem>| {
        assert!(fake.emit(
            &thread,
            EngineEvent::SessionRequestOpened {
                key: key.into(),
                item_id,
                kind: RequestKind::Approval,
                summary: "Allow the background edit?".into(),
                item: item.map(Box::new),
            },
        ));
    };
    let grants = [RequestOutcome::Accept, RequestOutcome::AcceptForSession];

    raise("k-cardless", None, None);
    eventually("cardless open", || open_approval(&host, &thread).is_some()).await;
    let cardless = open_approval(&host, &thread).unwrap().request_id;
    resolve(
        &host,
        &thread,
        &cardless,
        grants[1].clone(),
        "cardless-sess",
    )
    .await
    .expect_err("a session grant was never offered");
    assert!(answer_calls(&fake, &thread, "k-cardless").is_empty());
    resolve(&host, &thread, &cardless, grants[0].clone(), "cardless-ok")
        .await
        .expect("the engine named no options, so Accept fits");
    assert_eq!(
        answer_calls(&fake, &thread, "k-cardless"),
        vec![RequestOutcome::Accept]
    );

    let mut large = approval_item(
        &thread,
        &ItemId::new("approval:large"),
        "t",
        Some(vec![opt(ApprovalDecision::Decline, "Not now")]),
    );
    if let TurnItemBody::ApprovalRequest { prompt, .. } = &mut large.body {
        *prompt = Some("x".repeat(goat2_contracts::limits::BLOB_THRESHOLD_BYTES + 1024));
    }
    let unknown = [
        ("k-named", Some(ItemId::new("approval:not-sent")), None),
        ("k-large", None, Some(large)),
    ];
    for (key, item_id, item) in unknown {
        raise(key, item_id, item);
        eventually("open", || open_approval(&host, &thread).is_some()).await;
        let request = open_approval(&host, &thread).unwrap();
        assert!(request.item.is_none());
        for (index, grant) in grants.iter().enumerate() {
            resolve(
                &host,
                &thread,
                &request.request_id,
                grant.clone(),
                &format!("{key}-{index}"),
            )
            .await
            .expect_err("nothing is known about what this card offered");
        }
        assert!(answer_calls(&fake, &thread, key).is_empty());
        resolve(
            &host,
            &thread,
            &request.request_id,
            RequestOutcome::Decline,
            &format!("{key}-decline"),
        )
        .await
        .expect("Decline grants nothing");
    }
}
