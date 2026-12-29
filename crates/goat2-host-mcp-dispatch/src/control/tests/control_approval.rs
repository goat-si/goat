//! A person's approval of a control plan on a whole host: the card, the click, the lease and the person's own Undo.

use goat2_contracts::{ApprovalDecision, ControlReceiptStatus, ControlUndoState, TurnItemBody};
use goat2_host_ports::agent_approvals::AgentApprovals as _;
use tokio::task::JoinHandle;

use super::control_plane::{call, person_run, person_sets, plan, run, run_args, set};
use super::*;

/// A thread nobody works in.
fn idle_thread(host: &Host, like: &ThreadId) -> ThreadId {
    let thread = crate::core::commands::NewThread {
        kind: ThreadKind::User,
        title: "old notes".into(),
        bot_id: None,
        parent: None,
        launched_by: None,
        bot_work_kind: None,
        side_chat_of: None,
        engine: host.store().card(like).unwrap().engine,
        project_id: None,
    };
    let created = crate::core::commands::create_thread(host, None, thread);
    created.unwrap().id
}

/// Calls control.run in a task of its own and waits until the thread has count cards.
async fn asks(
    host: &Host,
    caller: &Caller,
    args: Value,
    count: usize,
) -> (JoinHandle<SurfaceResult>, String) {
    let task = {
        let (host, caller) = (host.clone(), caller.clone());
        tokio::spawn(async move { run(&host, &caller, args).await })
    };
    let opened = async {
        loop {
            let cards = opened_grant_requests(host, &caller.thread_id);
            if cards.len() >= count {
                return cards[count - 1].clone();
            }
            assert!(!task.is_finished(), "it ended without a card");
            // discipline-allow: test-fixed-sleep bounded poll (20 s below) until the card is open
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    let id = tokio::time::timeout(Duration::from_secs(20), opened).await;
    (task, id.expect("a card opens"))
}

async fn answered(task: JoinHandle<SurfaceResult>) -> SurfaceResult {
    let limit = Duration::from_secs(20);
    tokio::time::timeout(limit, task)
        .await
        .expect("an answer")
        .unwrap()
}

/// The card of a request: its text, and the decisions it offers.
fn card(host: &Host, caller: &Caller, id: &str) -> (String, Vec<ApprovalDecision>) {
    let lines = host.store().read_after(&caller.thread_id, 0).unwrap();
    let opened = lines.into_iter().find_map(|line| match line.event {
        LogEvent::RequestOpened(opened) if opened.request_id.as_str() == id => Some(opened),
        _ => None,
    });
    let opened = opened.unwrap();
    assert!(opened.expires_at.is_some());
    let context = opened.context.unwrap();
    match opened.item.unwrap().body {
        TurnItemBody::ApprovalRequest {
            prompt, options, ..
        } => {
            let decisions = options.unwrap().into_iter().map(|option| option.decision);
            (
                format!("{}\n{context}", prompt.unwrap()),
                decisions.collect(),
            )
        }
        other => panic!("{other:?}"),
    }
}

async fn click(host: &Host, caller: &Caller, id: &str, outcome: RequestOutcome) {
    resolve_request(host, &caller.thread_id, id, outcome).await;
}

fn frame(id: &str, frame: Value) -> Value {
    json!({"id": id, "action": {"type": "invoke_control_frame", "frame": frame}})
}

#[tokio::test]
async fn one_click_applies_the_whole_plan_once() {
    let (host, _codex, dir, caller) = person_run(RuntimeMode::FullAccess).await;
    person_sets(
        &host,
        "publicWebhookBaseUrl",
        json!("https://old.example.com"),
    )
    .await;
    let steps = [
        set("a", "promptSuggestions", json!(false)),
        set(
            "b",
            "publicWebhookBaseUrl",
            json!("https://new.example.com"),
        ),
        set("c", "computerUseEnabled", json!(false)),
    ];
    let before = host.settings_store().get();
    let (task, id) = asks(&host, &caller, run_args(&steps, "r1"), 1).await;
    assert!(id.starts_with("grant_control_"));
    assert_eq!(
        host.settings_store().get(),
        before,
        "nothing runs before the click"
    );

    let (text, decisions) = card(&host, &caller, &id);
    let hash = ok_val(
        call(
            &host,
            &caller,
            "control.plan",
            json!({"plan": plan(&steps)}),
        )
        .await,
    );
    let hash = hash["planHash"].as_str().unwrap().to_owned();
    for shown in [
        "This machine",
        "R2, sensitive",
        "true \u{2192} false",
        "https://new.example.com",
        &hash,
    ] {
        assert!(text.contains(shown), "{shown} in {text}");
    }
    assert!(
        text.contains("(value hidden from agents)") && !text.contains("old.example.com"),
        "{text}"
    );
    assert_eq!(decisions.first(), Some(&ApprovalDecision::Accept));
    assert_eq!(decisions.last(), Some(&ApprovalDecision::Decline));

    click(&host, &caller, &id, RequestOutcome::Accept).await;
    let out = ok_val(answered(task).await);
    assert_eq!(out["state"], "applied", "{out}");
    assert_eq!(out["planHash"], json!(hash));
    assert_eq!(out["receiptId"], out["runId"]);
    assert!(out.get("leaseId").is_none());
    let now = host.settings_store().get();
    assert!(!now.prompt_suggestions && !now.computer_use_enabled);
    assert_eq!(
        now.public_webhook_base_url.as_deref(),
        Some("https://new.example.com")
    );
    let saved = std::fs::read_to_string(dir.path().join("control-runs.json")).unwrap();
    assert!(!saved.contains("old.example.com"), "{saved}");

    // The same call again reads the receipt. Another plan under the same id is refused. Neither asks or runs.
    person_sets(&host, "promptSuggestions", json!(true)).await;
    let again = ok_val(run(&host, &caller, run_args(&steps, "r1")).await);
    assert_eq!(again["receiptId"], out["receiptId"]);
    let other = [set("b", "goatBotAlerts", json!("off"))];
    let (_, reason, _) = err_parts(run(&host, &caller, run_args(&other, "r1")).await);
    assert_eq!(reason, "idempotency_mismatch");
    assert!(host.settings_store().get().prompt_suggestions);
    assert_eq!(opened_grant_requests(&host, &caller.thread_id).len(), 1);

    let log = std::fs::read_to_string(dir.path().join("audit/remote-calls.jsonl")).unwrap();
    for event in ["offer", "approve", "start", "finish"] {
        assert!(
            log.contains(&format!("human_approval.{event}/control.run/")),
            "{event}: {log}"
        );
    }
    assert!(log.contains("in_app_confirmation"));
    host.shutdown().await;
}

#[tokio::test]
async fn a_click_applies_the_plan_when_the_call_is_gone() {
    let (host, _codex, _dir, caller) = person_run(RuntimeMode::FullAccess).await;
    let args = run_args(&[set("a", "finalConfirm", json!(false))], "gone");
    person_sets(&host, "finalConfirm", json!(true)).await;
    let (task, id) = asks(&host, &caller, args.clone(), 1).await;
    task.abort();
    let _ = task.await;
    click(&host, &caller, &id, RequestOutcome::Accept).await;
    let out = ok_val(run(&host, &caller, args).await);
    assert_eq!(out["state"], "applied", "{out}");
    assert!(!host.settings_store().get().final_confirm);
    assert_eq!(opened_grant_requests(&host, &caller.thread_id).len(), 1);
    host.shutdown().await;
}

#[tokio::test]
async fn a_declined_plan_never_runs_and_is_not_asked_again_in_the_run() {
    let (host, _codex, _dir, caller) = person_run(RuntimeMode::FullAccess).await;
    let before = host.settings_store().get();
    let steps = [
        set(
            "a",
            "publicWebhookBaseUrl",
            json!("https://new.example.com"),
        ),
        set("b", "promptSuggestions", json!(false)),
    ];
    let (task, id) = asks(&host, &caller, run_args(&steps, "no"), 1).await;
    click(&host, &caller, &id, RequestOutcome::Decline).await;
    let (code, reason, _) = err_parts(answered(task).await);
    assert_eq!(
        (code, reason.as_str()),
        (ErrorCode::PermissionDenied, "capability_denied")
    );
    let (_, reason, _) = err_parts(run(&host, &caller, run_args(&steps, "again")).await);
    assert_eq!(reason, "capability_denied");
    assert_eq!(opened_grant_requests(&host, &caller.thread_id).len(), 1);
    assert_eq!(host.settings_store().get(), before);
    let runs = ok_val(call(&host, &caller, "control.status", json!({})).await);
    assert_eq!(runs["runs"], json!([]));
    host.shutdown().await;
}

/// The person approved what the card said. A hidden value that changed since makes it another change.
#[tokio::test]
async fn a_value_that_changed_after_the_card_opened_voids_the_click() {
    let (host, _codex, _dir, caller) = person_run(RuntimeMode::FullAccess).await;
    let steps = [set(
        "a",
        "publicWebhookBaseUrl",
        json!("https://new.example.com"),
    )];
    let (task, id) = asks(&host, &caller, run_args(&steps, "late"), 1).await;
    person_sets(
        &host,
        "publicWebhookBaseUrl",
        json!("https://mine.example.com"),
    )
    .await;
    click(&host, &caller, &id, RequestOutcome::Accept).await;
    let (_, reason, message) = err_parts(answered(task).await);
    assert_eq!(reason, "approval_state_changed");
    assert!(!message.contains("mine.example.com"));
    let now = host.settings_store().get().public_webhook_base_url;
    assert_eq!(now.as_deref(), Some("https://mine.example.com"));
    // Asked again, the person sees a new card.
    let (task, second) = asks(&host, &caller, run_args(&steps, "late"), 2).await;
    assert_ne!(id, second);
    click(&host, &caller, &second, RequestOutcome::Accept).await;
    ok_val(answered(task).await);
    host.shutdown().await;
}

#[tokio::test]
async fn a_lease_covers_the_same_personal_setting_in_the_same_run_until_it_is_revoked() {
    let (host, _codex, _dir, caller) = person_run(RuntimeMode::FullAccess).await;
    let width = |minutes: u32| [set("a", "projectServerIdleMinutes", json!(minutes))];
    let now = || host.settings_store().get().project_server_idle_minutes;
    let (task, id) = asks(&host, &caller, run_args(&width(11), "one"), 1).await;
    let (text, decisions) = card(&host, &caller, &id);
    assert!(decisions.contains(&ApprovalDecision::AcceptForSession));
    assert!(
        text.contains("any value") && text.contains("up to 10 times"),
        "{text}"
    );
    click(&host, &caller, &id, RequestOutcome::AcceptForSession).await;
    let out = ok_val(answered(task).await);
    let lease = out["leaseId"].as_str().unwrap().to_owned();

    let page = host.mcp().control_approvals().await.unwrap();
    assert_eq!(page.leases.len(), 1);
    assert_eq!(page.leases[0].lease_id, lease);
    assert_eq!(page.leases[0].target_nodes, page.receipts[0].target_nodes);
    assert_ne!(page.leases[0].target_nodes, ["This machine"]);
    assert!(
        page.leases[0].signed_display_fields[0]
            .value
            .ends_with("(10 left)")
    );

    // Another value of it needs no card. A second setting in the same plan does.
    ok_val(run(&host, &caller, run_args(&width(12), "two")).await);
    assert_eq!(now(), 12);
    assert_eq!(opened_grant_requests(&host, &caller.thread_id).len(), 1);
    let more = [
        width(13)[0].clone(),
        set("b", "goatBotAlerts", json!("off")),
    ];
    let (task, id) = asks(&host, &caller, run_args(&more, "three"), 2).await;
    click(&host, &caller, &id, RequestOutcome::Decline).await;
    answered(task).await;
    assert_eq!(now(), 12);

    // A run nobody started has no part in it.
    let other = unattended_run(&host, &caller.thread_id).await;
    let (task, id) = asks(&host, &other, run_args(&width(14), "other"), 1).await;
    click(&host, &other, &id, RequestOutcome::Decline).await;
    answered(task).await;

    host.mcp()
        .revoke_control_lease(lease.clone())
        .await
        .unwrap();
    assert!(
        host.mcp()
            .control_approvals()
            .await
            .unwrap()
            .leases
            .is_empty()
    );
    let (task, id) = asks(&host, &caller, run_args(&width(15), "four"), 3).await;
    assert_eq!(now(), 12);
    click(&host, &caller, &id, RequestOutcome::Accept).await;
    ok_val(answered(task).await);
    assert_eq!(now(), 15);
    assert!(
        host.mcp()
            .revoke_control_lease("lease_none".into())
            .await
            .is_err()
    );
    host.shutdown().await;
}

/// A sensitive change is leased only as the exact change. One that deletes or widens access never is.
#[tokio::test]
async fn what_cannot_be_leased_offers_no_lease() {
    let (host, _codex, _dir, caller) = person_run(RuntimeMode::FullAccess).await;
    let other = unattended_run(&host, &caller.thread_id).await.thread_id;
    let steps = [
        (
            set("a", "blockedBrowserHosts", json!(["bank.example.com"])),
            true,
        ),
        (set("a", "finalConfirm", json!(false)), false),
        (
            set("a", "remoteLiveAccess", json!({"desktop": "off"})),
            false,
        ),
        (set("a", "memoryEpisodicRetention", json!("30d")), false),
        (
            frame("a", json!({"type": "delete_thread", "threadId": other})),
            false,
        ),
    ];
    for (n, (step, leasable)) in steps.into_iter().enumerate() {
        let args = run_args(std::slice::from_ref(&step), &format!("k{n}"));
        let preview = call(
            &host,
            &caller,
            "control.plan",
            json!({"plan": args["plan"]}),
        )
        .await;
        assert!(!preview.is_error(), "{step}: {preview:?}");
        let (task, id) = asks(&host, &caller, args, n + 1).await;
        let (text, decisions) = card(&host, &caller, &id);
        assert_eq!(
            decisions.contains(&ApprovalDecision::AcceptForSession),
            leasable,
            "{step}"
        );
        assert!(
            !leasable || text.contains("only [\"bank.example.com\"]"),
            "{text}"
        );
        click(&host, &caller, &id, RequestOutcome::Decline).await;
        answered(task).await;
    }
    host.shutdown().await;
}

#[tokio::test]
async fn an_approved_delete_runs_and_a_step_that_cannot_run_asks_nobody() {
    let (host, _codex, _dir, caller) = person_run(RuntimeMode::FullAccess).await;
    let delete = |id: &str| [frame("d", json!({"type": "delete_thread", "threadId": id}))];
    for id in ["thr_missing", caller.thread_id.as_str()] {
        assert!(
            run(&host, &caller, run_args(&delete(id), id))
                .await
                .is_error()
        );
    }
    let missing = [frame(
        "m",
        json!({"type": "forget_machine", "nodeId": "device-x"}),
    )];
    assert!(
        run(&host, &caller, run_args(&missing, "m"))
            .await
            .is_error()
    );
    let long = [set(
        "l",
        "blockedBrowserHosts",
        json!(
            (0..90)
                .map(|n| format!("h{n}.example.com"))
                .collect::<Vec<_>>()
        ),
    )];
    let (_, reason, _) = err_parts(run(&host, &caller, run_args(&long, "l")).await);
    assert_eq!(reason, "plan_too_large_to_show");
    assert!(opened_grant_requests(&host, &caller.thread_id).is_empty());

    let other = idle_thread(&host, &caller.thread_id);
    let (task, id) = asks(&host, &caller, run_args(&delete(other.as_str()), "d"), 1).await;
    let (text, _) = card(&host, &caller, &id);
    assert!(
        text.contains("delete the thread \"old notes\"") && text.contains("cannot be undone"),
        "{text}"
    );
    click(&host, &caller, &id, RequestOutcome::Accept).await;
    let out = ok_val(answered(task).await);
    assert_eq!(out["state"], "applied", "{out}");
    assert!(host.store().card(&other).is_none());
    // The same call again gets the same receipt, although the thread it names is gone.
    let args = run_args(&delete(other.as_str()), "d");
    let again = ok_val(run(&host, &caller, args).await);
    assert_eq!(again["receiptId"], out["receiptId"]);
    assert_eq!(opened_grant_requests(&host, &caller.thread_id).len(), 1);
    host.shutdown().await;
}

#[tokio::test]
async fn only_an_approval_turns_computer_use_on() {
    let (host, _codex, _dir, caller) = person_run(RuntimeMode::FullAccess).await;
    person_sets(&host, "computerUseEnabled", json!(false)).await;
    let on = [set("on", "computerUseEnabled", json!(true))];
    let (task, id) = asks(&host, &caller, run_args(&on, "on"), 1).await;
    assert!(!host.settings_store().get().computer_use_enabled);
    click(&host, &caller, &id, RequestOutcome::Accept).await;
    ok_val(answered(task).await);
    assert!(host.settings_store().get().computer_use_enabled);
    host.shutdown().await;
}

#[tokio::test]
async fn the_person_takes_a_run_back_with_one_click() {
    let (host, _codex, _dir, caller) = person_run(RuntimeMode::FullAccess).await;
    person_sets(
        &host,
        "publicWebhookBaseUrl",
        json!("https://old.example.com"),
    )
    .await;
    let before = host.settings_store().get();
    let steps = [
        set(
            "url",
            "publicWebhookBaseUrl",
            json!("https://new.example.com"),
        ),
        set("tips", "promptSuggestions", json!(false)),
    ];
    let (task, id) = asks(&host, &caller, run_args(&steps, "u"), 1).await;
    click(&host, &caller, &id, RequestOutcome::Accept).await;
    let out = ok_val(answered(task).await);
    let receipt = out["receiptId"].as_str().unwrap().to_owned();

    // The agent learns that there is a value it may not see, and not the value.
    let undo = ok_val(call(&host, &caller, "control.undo", json!({"runId": receipt})).await);
    assert_eq!(
        undo["skipped"],
        json!([{"id": "url", "reason": "belongs_to_person"}])
    );
    assert!(!undo.to_string().contains("old.example.com"));

    let page = host.mcp().control_approvals().await.unwrap();
    assert_eq!(page.receipts[0].status, ControlReceiptStatus::Accepted);
    assert_eq!(page.receipts[0].undo, Some(ControlUndoState::Available));
    assert!(!json!(page).to_string().contains("old.example.com"));
    host.mcp().undo_control_run(receipt.clone()).await.unwrap();
    assert_eq!(host.settings_store().get(), before);
    assert_eq!(
        opened_grant_requests(&host, &caller.thread_id).len(),
        1,
        "no second question"
    );
    let page = host.mcp().control_approvals().await.unwrap();
    assert_eq!(page.receipts.len(), 2);
    let undone = page
        .receipts
        .iter()
        .find(|r| r.receipt_id == receipt)
        .unwrap();
    assert_eq!(undone.undo, Some(ControlUndoState::Undone));
    let again = host.mcp().undo_control_run(receipt).await.unwrap_err();
    assert_eq!(again.reason, "already_undone");
    host.shutdown().await;
}

#[tokio::test]
async fn an_undo_leaves_alone_what_changed_since_and_says_so() {
    let (host, _codex, _dir, caller) = person_run(RuntimeMode::FullAccess).await;
    let steps = [
        set(
            "url",
            "publicWebhookBaseUrl",
            json!("https://new.example.com"),
        ),
        set("tips", "promptSuggestions", json!(false)),
    ];
    let (task, id) = asks(&host, &caller, run_args(&steps, "u"), 1).await;
    click(&host, &caller, &id, RequestOutcome::Accept).await;
    let receipt = ok_val(answered(task).await)["receiptId"]
        .as_str()
        .unwrap()
        .to_owned();
    person_sets(
        &host,
        "publicWebhookBaseUrl",
        json!("https://mine.example.com"),
    )
    .await;
    let partly = host.mcp().undo_control_run(receipt).await.unwrap_err();
    assert_eq!(partly.reason, "partially_undone");
    let now = host.settings_store().get();
    assert!(now.prompt_suggestions);
    assert_eq!(
        now.public_webhook_base_url.as_deref(),
        Some("https://mine.example.com")
    );
    host.shutdown().await;
}

#[tokio::test]
async fn a_switch_to_an_account_nobody_is_signed_in_to_asks_nobody() {
    let (host, _codex, _dir, caller) = person_run(RuntimeMode::FullAccess).await;
    let switch = |expected: Value| {
        let action = json!({"type": "set_default_account", "driver": "codex", "instanceId": "codex", "expected": expected});
        [json!({"id": "s", "action": action})]
    };
    let step = switch(json!({"email": "Someone.Else@Example.com"}));
    let refused = run(&host, &caller, run_args(&step, "s")).await;
    let (_, reason, message) = err_parts(refused);
    assert!(
        matches!(reason.as_str(), "identity_unconfirmed" | "account_mismatch"),
        "{reason}"
    );
    assert!(!message.to_lowercase().contains("someone"), "{message}");
    let masked = switch(json!({"email": "s\u{2022}\u{2022}\u{2022}@example.com"}));
    let (code, ..) = err_parts(run(&host, &caller, run_args(&masked, "m")).await);
    assert_eq!(code, ErrorCode::InvalidRequest);
    assert!(opened_grant_requests(&host, &caller.thread_id).is_empty());
    host.shutdown().await;
}

/// An unanswered card closes with its offer, and nothing runs.
#[tokio::test]
async fn an_unanswered_card_closes_with_its_offer() {
    let (host, _codex, _dir, caller) = person_run(RuntimeMode::FullAccess).await;
    let before = host.settings_store().get();
    let (task, id) = asks(
        &host,
        &caller,
        run_args(&[set("a", "goatBotAlerts", json!("off"))], "x"),
        1,
    )
    .await;
    // Past the end of the offer, whenever the host started to wait for the answer.
    tokio::time::pause();
    let ttl = goat2_host_mcp::human_approval_lease::OFFER_TTL_MS.unsigned_abs();
    for _ in 0..2_000 {
        if task.is_finished() {
            break;
        }
        tokio::time::advance(Duration::from_millis(ttl)).await;
        // discipline-allow: test-fixed-sleep bounded poll (10 s cap); blocking threads need real time under a paused clock
        std::thread::sleep(Duration::from_millis(5));
    }
    let (_, reason, _) = err_parts(task.await.unwrap());
    tokio::time::resume();
    assert_eq!(reason, "approval_offer_expired");
    let open = host.store().fold(&caller.thread_id).unwrap().open_requests;
    assert!(open.iter().all(|request| request.request_id.as_str() != id));
    assert_eq!(host.settings_store().get(), before);
    host.shutdown().await;
}

/// The Vault fence is changed only from the person's own device, which a click on a card does not prove.
#[tokio::test]
async fn a_plan_never_touches_the_vault_fence() {
    let (host, _codex, _dir, caller) = person_run(RuntimeMode::FullAccess).await;
    let before = host.settings_store().get();
    for on in [true, false] {
        let steps = [
            set("a", "promptSuggestions", json!(false)),
            set("b", "vaultFenceEnabled", json!(on)),
        ];
        let args = run_args(&steps, "fence");
        let plan = json!({ "plan": args["plan"] });
        for result in [
            call(&host, &caller, "control.plan", plan).await,
            run(&host, &caller, args).await,
        ] {
            let (code, reason, _) = err_parts(result);
            assert_eq!(
                (code, reason.as_str()),
                (ErrorCode::PermissionDenied, "not_allowed")
            );
        }
    }
    assert!(opened_grant_requests(&host, &caller.thread_id).is_empty());
    assert_eq!(host.settings_store().get(), before);
    host.shutdown().await;
}

/// Slack resolves a card straight in the thread, with the name of who clicked. That click is not made in GOAT.
#[tokio::test]
async fn a_messenger_button_never_approves_a_plan() {
    use crate::core::actor::{Msg, Resolution};
    let (host, _codex, _dir, caller) = person_run(RuntimeMode::FullAccess).await;
    let steps = [set("a", "goatBotAlerts", json!("off"))];
    let before = host.settings_store().get();
    let (task, id) = asks(&host, &caller, run_args(&steps, "slack"), 1).await;
    for outcome in [RequestOutcome::Accept, RequestOutcome::AcceptForSession] {
        let resolution = Resolution {
            request_id: id.as_str().into(),
            outcome,
            option_id: None,
            text: None,
            answers: None,
            answered_by: Some("Slack user <@U1>".into()),
        };
        let answer =
            crate::core::commands::ask(&host, &caller.thread_id, |tx| Msg::Resolve(resolution, tx));
        assert!(answer.await.is_err());
    }
    assert!(!task.is_finished());
    assert_eq!(host.settings_store().get(), before);
    click(&host, &caller, &id, RequestOutcome::Accept).await;
    ok_val(answered(task).await);
    host.shutdown().await;
}

/// Stop takes the command lock and then the thread's, so a step that waits for the command lock may not hold the other.
#[tokio::test]
async fn a_run_that_waits_for_a_command_holds_no_lock_of_its_thread_and_has_no_outcome_yet() {
    let (host, _codex, _dir, caller) = person_run(RuntimeMode::FullAccess).await;
    let args = run_args(&[set("a", "promptSuggestions", json!(false))], "slow");
    let held = host.command_lock().lock("test").await;
    let task = {
        let (host, caller, args) = (host.clone(), caller.clone(), args.clone());
        tokio::spawn(async move { run(&host, &caller, args).await })
    };
    let receipts = host.options().data_dir.join("control-runs.json");
    let sending = async {
        while !receipts.exists() {
            // discipline-allow: test-fixed-sleep bounded poll (20 s below) until the step is being sent
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    let limit = Duration::from_secs(20);
    tokio::time::timeout(limit, sending).await.unwrap();
    assert!(!task.is_finished());
    let fence = host.fence_lock(&caller.thread_id);
    assert!(fence.try_lock().is_ok(), "the step holds the thread");

    let (_, reason, _) = err_parts(run(&host, &caller, args.clone()).await);
    assert_eq!(reason, "still_running");
    let page = host.mcp().control_approvals().await.unwrap();
    assert!(page.receipts.is_empty(), "{page:?}");
    let runs = ok_val(call(&host, &caller, "control.status", json!({})).await);
    let run_id = runs["runs"][0]["runId"].as_str().unwrap().to_owned();
    let undo = host.mcp().undo_control_run(run_id).await.unwrap_err();
    assert_eq!(undo.reason, "still_running");

    drop(held);
    let out = ok_val(answered(task).await);
    assert_eq!(out["state"], "applied", "{out}");
    let again = ok_val(run(&host, &caller, args).await);
    assert_eq!(again, out);
    host.shutdown().await;
}

#[tokio::test]
async fn every_call_of_one_run_gets_its_final_receipt() {
    let (host, _codex, _dir, caller) = person_run(RuntimeMode::FullAccess).await;
    for n in 0..8_u32 {
        let steps = [
            set("a", "projectServerIdleMinutes", json!(40 + n)),
            set("b", "promptSuggestions", json!(n % 2 == 1)),
        ];
        let args = run_args(&steps, &format!("many{n}"));
        let (first, id) = asks(&host, &caller, args.clone(), n as usize + 1).await;
        let more = |args: Value| {
            let (host, caller) = (host.clone(), caller.clone());
            tokio::spawn(async move { run(&host, &caller, args).await })
        };
        let second = more(args.clone());
        click(&host, &caller, &id, RequestOutcome::Accept).await;
        let third = more(args.clone());
        let out = ok_val(answered(first).await);
        assert_eq!(out["state"], "applied", "{out}");
        assert_eq!(ok_val(answered(second).await), out);
        assert_eq!(ok_val(answered(third).await), out);
    }
    assert_eq!(opened_grant_requests(&host, &caller.thread_id).len(), 8);
    host.shutdown().await;
}

/// The lease is for the change the person allowed. A routine step beside it is not part of it.
#[tokio::test]
async fn a_lease_does_not_carry_a_routine_step_along() {
    let (host, _codex, _dir, caller) = person_run(RuntimeMode::ApprovalRequired).await;
    let idle = |minutes: u32| set("a", "projectServerIdleMinutes", json!(minutes));
    let (task, id) = asks(&host, &caller, run_args(&[idle(11)], "one"), 1).await;
    click(&host, &caller, &id, RequestOutcome::AcceptForSession).await;
    ok_val(answered(task).await);
    ok_val(run(&host, &caller, run_args(&[idle(12)], "two")).await);
    let mixed = [idle(13), set("b", "promptSuggestions", json!(false))];
    let (task, id) = asks(&host, &caller, run_args(&mixed, "three"), 2).await;
    assert!(host.settings_store().get().prompt_suggestions);
    click(&host, &caller, &id, RequestOutcome::Decline).await;
    answered(task).await;
    assert_eq!(host.settings_store().get().project_server_idle_minutes, 12);
    host.shutdown().await;
}

#[tokio::test]
async fn the_id_of_an_approved_run_is_never_given_to_another_plan() {
    let (host, _codex, _dir, caller) = person_run(RuntimeMode::FullAccess).await;
    let approved = [set("a", "goatBotAlerts", json!("off"))];
    let (task, id) = asks(&host, &caller, run_args(&approved, "same"), 1).await;
    click(&host, &caller, &id, RequestOutcome::Accept).await;
    let out = ok_val(answered(task).await);
    let routine = [set("a", "promptSuggestions", json!(false))];
    let (_, reason, _) = err_parts(run(&host, &caller, run_args(&routine, "same")).await);
    assert_eq!(reason, "idempotency_mismatch");
    assert!(host.settings_store().get().prompt_suggestions);
    let page = host.mcp().control_approvals().await.unwrap();
    assert_eq!(page.receipts.len(), 1);
    assert_eq!(page.receipts[0].receipt_id, out["receiptId"]);
    assert_eq!(page.receipts[0].undo, Some(ControlUndoState::Available));
    host.shutdown().await;
}

/// What a person's setting was before is kept in memory. Once that is gone, nobody guesses it.
#[tokio::test]
async fn an_undo_needs_the_value_that_was_there_before() {
    let (host, _codex, _dir, caller) = person_run(RuntimeMode::FullAccess).await;
    // From a default that the settings file leaves out.
    let steps = [
        set("a", "projectServerIdleMinutes", json!(45)),
        set("b", "finalConfirm", json!(true)),
        set(
            "c",
            "publicWebhookBaseUrl",
            json!("https://new.example.com"),
        ),
    ];
    let (task, id) = asks(&host, &caller, run_args(&steps, "kept"), 1).await;
    click(&host, &caller, &id, RequestOutcome::Accept).await;
    let receipt = ok_val(answered(task).await)["receiptId"].clone();
    let receipt = receipt.as_str().unwrap();

    // Another start knows the receipt and not the values. Here the receipt gets an id nothing was kept for.
    let file = host.options().data_dir.join("control-runs.json");
    let saved = std::fs::read_to_string(&file).unwrap();
    std::fs::write(&file, saved.replace(receipt, "ctl_restarted")).unwrap();
    let page = host.mcp().control_approvals().await.unwrap();
    assert_eq!(page.receipts[0].undo, None);
    let refused = host.mcp().undo_control_run("ctl_restarted".into()).await;
    assert_eq!(refused.unwrap_err().reason, "nothing_to_undo");
    assert!(host.settings_store().get().final_confirm);

    std::fs::write(&file, saved).unwrap();
    host.mcp().undo_control_run(receipt.into()).await.unwrap();
    let now = host.settings_store().get();
    assert_eq!(now.project_server_idle_minutes, 30);
    assert!(!now.final_confirm);
    assert_eq!(now.public_webhook_base_url, None);
    host.shutdown().await;
}

#[tokio::test]
async fn an_open_card_keeps_its_id_from_another_plan() {
    let (host, _codex, _dir, caller) = person_run(RuntimeMode::FullAccess).await;
    let asked = [set("a", "goatBotAlerts", json!("off"))];
    let (task, id) = asks(&host, &caller, run_args(&asked, "open"), 1).await;
    let routine = [set("a", "promptSuggestions", json!(false))];
    let (_, reason, _) = err_parts(run(&host, &caller, run_args(&routine, "open")).await);
    assert_eq!(reason, "idempotency_mismatch");
    assert!(host.settings_store().get().prompt_suggestions);
    click(&host, &caller, &id, RequestOutcome::Accept).await;
    assert_eq!(ok_val(answered(task).await)["state"], "applied");
    host.shutdown().await;
}
