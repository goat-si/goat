//! Tests for `thread.set_model`: switching an existing thread's model and/or reasoning options
//! while preserving conversation history and worktree, plus authorization/safety guards.

use crate::HostMcp as _;
use goat2_contracts::{
    ClientFrame, InputMode, LogEvent, ModelSelection, ProviderOptionSelection,
    ProviderOptionSelectionValue, RuntimeMode,
};
use serde_json::json;

use super::task_cancel_pending_start_tests::{
    HANG_GUARD, fixture, run_finished, send_input, send_input_as,
};
use crate::api::{
    Caller, ErrorCode, McpHost, SurfaceResult, ThreadInterruptArgs, ThreadModelSelectionPatch,
    ThreadSendArgs, ThreadSetModelArgs, WsHost,
};
use crate::engine::fake::FakeCall;

fn patch(v: serde_json::Value) -> ThreadModelSelectionPatch {
    serde_json::from_value(v).expect("valid ThreadModelSelectionPatch")
}

/// Starts a real active turn on `fx.parent` (with `auto_finish: false`) so `fx.parent`'s actor
/// owns the active run across child wakes and `ChangeThread` commands.
async fn active_parent_caller(fx: &super::task_cancel_pending_start_tests::Fixture) -> Caller {
    send_input_as(&fx.host, &fx.parent, "parent-active-input", "parent work").await;
    tokio::time::timeout(HANG_GUARD, async {
        loop {
            if let Some(rt) = fx.host.runtime_of(&fx.parent)
                && let Some(run_id) = rt.active_run
                && fx.fake.calls().iter().any(
                    |c| matches!(c, FakeCall::Turn { thread_id, .. } if thread_id == &fx.parent),
                )
            {
                return Caller {
                    process_generation: rt.process_generation,
                    thread_id: fx.parent.clone(),
                    run_id,
                    kind: goat2_contracts::ThreadKind::User,
                };
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("parent active run started")
}

#[tokio::test]
async fn interrupt_switch_effort_and_resume_preserves_conversation_and_worktree() {
    let fx = fixture(|_| {}).await;
    let caller = active_parent_caller(&fx).await;
    let mut cards = fx.host.subscribe_card_updates();
    let original_cwd = fx.host.store().card(&fx.child).unwrap().engine.cwd;

    // Seed an initial effort (`xhigh`) on the child thread, then start a running turn.
    let seed = fx
        .host
        .mcp()
        .thread_set_model(
            &caller,
            ThreadSetModelArgs {
                thread_id: Some(fx.child.clone()),
                host: None,
                model_selection: patch(json!({
                    "options": [{"id": "reasoningEffort", "value": "xhigh"}]
                })),
                client_request_id: "seed-xhigh".into(),
            },
        )
        .await;
    assert!(matches!(seed, SurfaceResult::Ok { .. }), "{seed:?}");

    send_input(&fx.host, &fx.child).await;
    // Wait for the child's first turn to start on the engine.
    tokio::time::timeout(HANG_GUARD, async {
        loop {
            if fx
                .fake
                .calls()
                .iter()
                .any(|c| matches!(c, FakeCall::Turn { thread_id, .. } if thread_id == &fx.child))
            {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("first turn started");

    // Interrupt the running child turn via MCP.
    let interrupted = fx
        .host
        .mcp()
        .thread_interrupt(
            &caller,
            ThreadInterruptArgs {
                thread_id: fx.child.clone(),
                run_id: None,
                host: None,
                reason: Some("Switch reasoning effort from xhigh to high".into()),
                client_request_id: "int-switch-1".into(),
                stop_cascade: false,
            },
        )
        .await;
    assert!(
        matches!(interrupted, SurfaceResult::Ok { .. }),
        "{interrupted:?}"
    );
    let run1 = fx
        .host
        .store()
        .read_after(&fx.child, 0)
        .unwrap()
        .into_iter()
        .find_map(|l| match l.event {
            LogEvent::RunStarted(r) => Some(r.run_id),
            _ => None,
        })
        .expect("first run id");
    run_finished(&fx.host, &mut cards, &fx.child, &run1).await;

    // Switch reasoning effort (`xhigh` -> `high`) and model via `thread.set_model`.
    let switched = fx
        .host
        .mcp()
        .thread_set_model(
            &caller,
            ThreadSetModelArgs {
                thread_id: Some(fx.child.clone()),
                host: None,
                model_selection: patch(json!({
                    "model": "gpt-6.1-terra",
                    "options": [{"id": "reasoningEffort", "value": "high"}]
                })),
                client_request_id: "switch-high".into(),
            },
        )
        .await;
    let SurfaceResult::Ok { value, .. } = switched else {
        panic!("expected thread.set_model Ok, got {switched:?}");
    };
    assert_eq!(value["threadId"], json!(fx.child));
    assert_eq!(value["modelSelection"]["model"], json!("gpt-6.1-terra"));

    let card_after = fx.host.store().card(&fx.child).unwrap();
    assert_eq!(
        card_after.engine.cwd, original_cwd,
        "worktree cwd must be preserved"
    );
    assert_eq!(
        card_after.engine.model_selection,
        ModelSelection {
            instance_id: "codex".into(),
            model: "gpt-6.1-terra".into(),
            options: Some(vec![ProviderOptionSelection {
                id: "reasoningEffort".into(),
                value: ProviderOptionSelectionValue::Text("high".into()),
            }]),
        }
    );

    // Resume the thread with a follow-up message and verify the engine receives the updated selection
    // while keeping the existing conversation history.
    let sent = fx
        .host
        .mcp()
        .thread_send(
            &caller,
            ThreadSendArgs {
                thread_id: fx.child.clone(),
                host: None,
                text: "Resume with high effort".into(),
                mode: Some(InputMode::Followup),
                client_request_id: Some("resume-after-switch".into()),
                wait_for_reply: None,
                wait_timeout_ms: None,
                reply_to: None,
                attachments: None,
                purpose: None,
                subject: None,
            },
        )
        .await;
    assert!(matches!(sent, SurfaceResult::Ok { .. }), "{sent:?}");

    let second_model = tokio::time::timeout(HANG_GUARD, async {
        loop {
            let models: Vec<_> = fx
                .fake
                .calls()
                .into_iter()
                .filter_map(|c| match c {
                    FakeCall::Turn {
                        thread_id, model, ..
                    } if thread_id == fx.child => Some(model),
                    _ => None,
                })
                .collect();
            if models.len() >= 2 {
                break models[1].clone();
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("second turn started");

    assert_eq!(second_model, "gpt-6.1-terra");
    let start_count = fx
        .fake
        .calls()
        .into_iter()
        .filter(|c| matches!(c, FakeCall::Start { thread_id, .. } if thread_id == &fx.child))
        .count();
    assert_eq!(
        start_count, 1,
        "live engine session must be reused without restart"
    );
}

#[tokio::test]
async fn thread_set_model_refuses_archived_and_runtime_mode_escalation_and_allows_self() {
    let fx = fixture(|_| {}).await;
    let caller = active_parent_caller(&fx).await;

    // 1. Self-target same-provider option update succeeds without deadlock.
    let self_res = fx
        .host
        .mcp()
        .thread_set_model(
            &caller,
            ThreadSetModelArgs {
                thread_id: None,
                host: None,
                model_selection: patch(json!({
                    "options": {"reasoningEffort": "high"}
                })),
                client_request_id: "self-high".into(),
            },
        )
        .await;
    assert!(matches!(self_res, SurfaceResult::Ok { .. }), "{self_res:?}");

    // 2. Runtime-mode escalation refused (caller ApprovalRequired cannot mutate FullAccess child).
    fx.host
        .command(ClientFrame::ChangeThread {
            machine: None,
            req_id: "r-downgrade".into(),
            client_request_id: "r-downgrade".into(),
            thread_id: fx.parent.clone(),
            model_selection: None,
            runtime_mode: Some(RuntimeMode::ApprovalRequired),
            interaction_mode: None,
            follow_up_mode: None,
        })
        .await
        .expect("downgrade caller mode");
    let escalated = fx
        .host
        .mcp()
        .thread_set_model(
            &caller,
            ThreadSetModelArgs {
                thread_id: Some(fx.child.clone()),
                host: None,
                model_selection: patch(json!({"model": "gpt-6.1-terra"})),
                client_request_id: "esc-1".into(),
            },
        )
        .await;
    assert!(
        matches!(
            escalated,
            SurfaceResult::Error { ref error }
                if error.code == ErrorCode::PermissionDenied
                    && error.reason == "runtime_mode_escalation_denied"
        ),
        "expected runtime_mode_escalation_denied, got {escalated:?}"
    );

    // Restore caller mode, archive child, verify archived thread refused.
    fx.host
        .command(ClientFrame::ChangeThread {
            machine: None,
            req_id: "r-restore".into(),
            client_request_id: "r-restore".into(),
            thread_id: fx.parent.clone(),
            model_selection: None,
            runtime_mode: Some(RuntimeMode::FullAccess),
            interaction_mode: None,
            follow_up_mode: None,
        })
        .await
        .expect("restore caller mode");
    fx.host
        .command(ClientFrame::ArchiveThread {
            machine: None,
            req_id: "r-arch".into(),
            client_request_id: "r-arch".into(),
            thread_id: fx.child.clone(),
            archived: true,
        })
        .await
        .expect("archive child");
    let archived = fx
        .host
        .mcp()
        .thread_set_model(
            &caller,
            ThreadSetModelArgs {
                thread_id: Some(fx.child.clone()),
                host: None,
                model_selection: patch(json!({"model": "gpt-6.1-terra"})),
                client_request_id: "arch-1".into(),
            },
        )
        .await;
    assert!(
        matches!(
            archived,
            SurfaceResult::Error { ref error }
                if error.code == ErrorCode::FailedPrecondition
                    && error.reason == "thread_archived"
        ),
        "expected thread_archived, got {archived:?}"
    );
}

#[tokio::test]
async fn thread_set_model_blocks_plan_option_smuggling_preserves_plan_mode_and_isolates_keys() {
    let fx = fixture(|_| {}).await;
    let caller = active_parent_caller(&fx).await;

    // 1. Blank clientRequestId refused.
    let blank = fx
        .host
        .mcp()
        .thread_set_model(
            &caller,
            ThreadSetModelArgs {
                thread_id: Some(fx.child.clone()),
                host: None,
                model_selection: patch(json!({"model": "gpt-6.1-terra"})),
                client_request_id: "   ".into(),
            },
        )
        .await;
    assert!(
        matches!(blank, SurfaceResult::Error { ref error } if error.code == ErrorCode::InvalidRequest),
        "expected InvalidRequest for blank key, got {blank:?}"
    );

    // 2. Plan / permission mode option smuggling is refused.
    for key in ["mode", "permissionMode", "collaborationMode", "planMode"] {
        let smuggle = fx
            .host
            .mcp()
            .thread_set_model(
                &caller,
                ThreadSetModelArgs {
                    thread_id: Some(fx.child.clone()),
                    host: None,
                    model_selection: patch(json!({
                        "options": [{"id": key, "value": "default"}]
                    })),
                    client_request_id: format!("smuggle-{key}"),
                },
            )
            .await;
        assert!(
            matches!(
                smuggle,
                SurfaceResult::Error { ref error } if error.code == ErrorCode::InvalidRequest
            ),
            "expected InvalidRequest smuggling {key}, got {smuggle:?}"
        );
    }

    // 3. Option-based Plan mode on a target thread is preserved across a model switch.
    fx.host
        .command(ClientFrame::ChangeThread {
            machine: None,
            req_id: "seed-plan-opt".into(),
            client_request_id: "seed-plan-opt".into(),
            thread_id: fx.child.clone(),
            model_selection: Some(ModelSelection {
                instance_id: "codex".into(),
                model: "gpt-5".into(),
                options: Some(vec![ProviderOptionSelection {
                    id: "permissionMode".into(),
                    value: ProviderOptionSelectionValue::Text("plan".into()),
                }]),
            }),
            runtime_mode: None,
            interaction_mode: None,
            follow_up_mode: None,
        })
        .await
        .expect("seed option-based plan mode");
    let switched = fx
        .host
        .mcp()
        .thread_set_model(
            &caller,
            ThreadSetModelArgs {
                thread_id: Some(fx.child.clone()),
                host: None,
                model_selection: patch(json!({"model": "gpt-6.1-terra"})),
                client_request_id: "plan-preserve-1".into(),
            },
        )
        .await;
    assert!(matches!(switched, SurfaceResult::Ok { .. }), "{switched:?}");
    let after = fx.host.store().card(&fx.child).unwrap();
    assert!(
        crate::core::is_plan_mode_card(&after),
        "option-based Plan mode must survive a model switch: {:?}",
        after.engine.model_selection
    );

    // 4. Cross-provider switch on an actively running child thread is refused with provider_switch_busy.
    send_input_as(&fx.host, &fx.child, "child-active-run", "running work").await;
    let child_run = tokio::time::timeout(HANG_GUARD, async {
        loop {
            if let Some(rt) = fx.host.runtime_of(&fx.child)
                && let Some(run_id) = rt.active_run
                && fx
                    .host
                    .store()
                    .card(&fx.child)
                    .is_some_and(|c| c.active_run_id.is_some())
            {
                break (rt.process_generation, run_id);
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("child active run recorded");
    let busy_switch = fx
        .host
        .mcp()
        .thread_set_model(
            &caller,
            ThreadSetModelArgs {
                thread_id: Some(fx.child.clone()),
                host: None,
                model_selection: patch(json!({
                    "instanceId": "claude",
                    "model": "claude-opus-5-5"
                })),
                client_request_id: "cross-provider-busy".into(),
            },
        )
        .await;
    assert!(
        matches!(
            busy_switch,
            SurfaceResult::Error { ref error }
                if error.code == ErrorCode::FailedPrecondition
                    && error.reason == "provider_switch_busy"
        ),
        "expected provider_switch_busy on active child, got {busy_switch:?}"
    );

    // 5. Same clientRequestId from a different caller does not collide in host DedupeCache.
    let other_caller = Caller {
        process_generation: child_run.0,
        thread_id: fx.child.clone(),
        run_id: child_run.1,
        kind: goat2_contracts::ThreadKind::Worker,
    };
    let reused_key_other_caller = fx
        .host
        .mcp()
        .thread_set_model(
            &other_caller,
            ThreadSetModelArgs {
                thread_id: None,
                host: None,
                model_selection: patch(
                    json!({"options": [{"id": "reasoningEffort", "value": "low"}]}),
                ),
                client_request_id: "plan-preserve-1".into(),
            },
        )
        .await;
    assert!(
        matches!(reused_key_other_caller, SurfaceResult::Ok { .. }),
        "namespaced command key must isolate callers: {reused_key_other_caller:?}"
    );
}
