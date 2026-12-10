//! Slack's agent surface on the host, over the fake helper and a held fake engine: live status
//! (agent, Assistant, `eyes` fallback) settled when the run ends, native streaming that the
//! outbox never repeats, Stop from Slack, suggested prompts, request cards answered with buttons,
//! `list_channels`, and a bound bot's name on its replies.

use goat2_contracts::{
    EngineItemLocator, ItemId, LogEvent, NotifyKind, RequestId, RequestKind, RequestOutcome,
    RunOutcome, SlackChannelOp, SlackOutboxEntry, SlackOutboxStatus, ThreadId, TurnItemBody,
    UserInputOption, UserInputQuestion, UserNotified,
};
use goat2_host_channels::slack::SlackDeliveryResult;
use serde_json::{Value, json};

use super::super::agent::{LOADING_MESSAGES, Shown};
use super::*;
use crate::engine::fake::{FakeScript, assistant_item};
use crate::engine::{EngineEvent, TurnOutcome};

const CHANNEL: &str = "C0123456789";

fn held() -> FakeScript {
    FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    }
}

async fn connected(script: FakeScript) -> (Harness, Arc<super::super::SlackRuntime>, u64) {
    let h = harness_with(script).await;
    handle_command(&h.host, configure(true)).await.unwrap();
    let rt = runtime(&h.host).unwrap();
    let lease_seq = rt.running_lease(DEFAULT_CONNECTION_ID).unwrap();
    rt.manager()
        .auth()
        .link_user(DEFAULT_CONNECTION_ID, "T0123", "U0ALICE", "owner", 1)
        .unwrap();
    (h, rt, lease_seq)
}

/// Answers from `special` first, else as the default helper does.
fn answer_with(
    h: &Harness,
    special: impl Fn(&str, &Value) -> Option<Result<Value, SlackTransportError>> + Send + Sync + 'static,
) {
    *h.helper.answer.lock().unwrap() = Box::new(move |method, params| {
        special(method, params).unwrap_or_else(|| default_answer(method, params))
    });
}

fn slack_refusal(code: &str) -> SlackTransportError {
    SlackTransportError::Slack {
        slack_error: code.into(),
        message: format!("Slack answered {code}"),
    }
}

/// Alice (linked) mentions the bot in a channel: the conversation's bot thread, its turn started.
async fn ask_bot(
    h: &Harness,
    rt: &Arc<super::super::SlackRuntime>,
    lease_seq: u64,
    event_id: &str,
    ts: &str,
) -> ThreadId {
    let handoff = format!("h-{event_id}");
    h.emit(SlackBridgeEvent::Inbound {
        connection_id: DEFAULT_CONNECTION_ID.into(),
        handoff_id: handoff.clone(),
        envelope: mention(event_id, ts, "U0ALICE", lease_seq),
    });
    let answer = wait_for(|| {
        h.calls("slack/inbound_result")
            .into_iter()
            .find(|p| p["handoffId"] == handoff.as_str())
    })
    .await;
    assert_eq!(answer["ok"], true, "{answer}");
    let conversation = rt
        .conversations()
        .by_key(DEFAULT_CONNECTION_ID, &format!("T0123:{CHANNEL}:{ts}"))
        .unwrap()
        .expect("conversation");
    ThreadId::new(conversation.thread_id)
}

async fn turn_of(h: &Harness, thread: &ThreadId) -> String {
    wait_for(|| h.engine.active_turn(thread)).await
}

async fn say(h: &Harness, thread: &ThreadId, item: &ItemId, text: &str) {
    let turn_id = turn_of(h, thread).await;
    assert!(h.engine.emit(
        thread,
        EngineEvent::TextDelta {
            turn_id,
            item_id: item.clone(),
            text: text.into(),
        },
    ));
}

async fn complete(h: &Harness, thread: &ThreadId, item: &ItemId, full: &str) {
    let turn_id = turn_of(h, thread).await;
    h.engine.emit(
        thread,
        EngineEvent::ItemCompleted {
            turn_id: turn_id.clone(),
            item: Box::new(assistant_item(thread, item, &turn_id, full)),
            locator: Some(EngineItemLocator {
                turn_id: turn_id.clone(),
                item_id: item.to_string(),
            }),
        },
    );
    h.engine.emit(
        thread,
        EngineEvent::TurnFinished {
            turn_id,
            outcome: TurnOutcome::Done,
        },
    );
}

fn posts_of(h: &Harness, text: &str) -> usize {
    h.calls("slack/post")
        .iter()
        .filter(|p| p["text"] == text)
        .count()
}

fn lines(h: &Harness, thread: &ThreadId) -> Vec<goat2_contracts::LogLine> {
    h.host.inner.store.read_after(thread, 0).unwrap()
}

/// The outbox scan has passed the line `seq` of the thread.
fn scanned_past(rt: &super::super::SlackRuntime, thread: &ThreadId, seq: u64) -> bool {
    rt.conversations()
        .by_thread(thread.as_str())
        .unwrap()
        .is_some_and(|c| c.notified_seq >= seq)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn status_falls_back_to_an_eyes_reaction_and_settles_when_the_run_ends() {
    let (h, rt, lease_seq) = connected(held()).await;
    answer_with(&h, |method, _| {
        (method == "slack/set_status").then(|| Err(slack_refusal("not_allowed")))
    });
    let root = "1700000400.000100";
    let thread = ask_bot(&h, &rt, lease_seq, "EvStatus1", root).await;

    let added = wait_for(|| {
        h.calls("slack/react")
            .into_iter()
            .find(|p| p["action"] == "add")
    })
    .await;
    assert_eq!(added["name"], "eyes");
    assert_eq!(added["timestamp"], root);
    assert_eq!(added["channelId"], CHANNEL);
    assert_eq!(added["leaseSeq"], lease_seq);
    let statuses = h.calls("slack/set_status");
    assert_eq!(statuses.len(), 2, "{statuses:?}");
    assert_eq!(statuses[0]["mode"], "agent");
    assert_eq!(statuses[0]["status"], "processing");
    assert_eq!(statuses[0]["threadTs"], root);
    assert_eq!(statuses[1]["mode"], "assistant");
    assert_eq!(statuses[1]["threadTs"], root);
    assert_eq!(statuses[1]["loadingMessages"], json!(LOADING_MESSAGES));
    assert!(matches!(
        rt.agent.shown(thread.as_str()),
        Shown::Eyes { .. }
    ));

    turn_of(&h, &thread).await;
    assert!(h.engine.finish_turn(&thread, "Staging is deployed."));
    let removed = wait_for(|| {
        h.calls("slack/react")
            .into_iter()
            .find(|p| p["action"] == "remove")
    })
    .await;
    assert_eq!(removed["name"], "eyes");
    assert_eq!(removed["timestamp"], root);
    // A status that failed never holds back the reply.
    let post = wait_for(|| {
        h.calls("slack/post")
            .into_iter()
            .find(|p| p["text"] == "Staging is deployed.")
    })
    .await;
    assert_eq!(post["useMarkdownBlock"], true);
    assert_eq!(post["replyAddress"]["threadTs"], root);
    wait_for(|| (rt.agent.shown(thread.as_str()) == Shown::Idle).then_some(())).await;
    h.host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn agent_status_shows_processing_and_returns_to_active() {
    let (h, rt, lease_seq) = connected(held()).await;
    let root = "1700000410.000100";
    let thread = ask_bot(&h, &rt, lease_seq, "EvStatus2", root).await;
    let busy = wait_for(|| h.calls("slack/set_status").into_iter().next()).await;
    assert_eq!(busy["mode"], "agent");
    assert_eq!(busy["status"], "processing");
    turn_of(&h, &thread).await;
    assert!(h.engine.finish_turn(&thread, "Done."));
    let idle = wait_for(|| {
        h.calls("slack/set_status")
            .into_iter()
            .find(|p| p["status"] == "active")
    })
    .await;
    assert_eq!(idle["mode"], "agent");
    assert_eq!(idle["threadTs"], root);
    assert!(h.calls("slack/react").is_empty(), "no fallback was needed");
    h.host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn streamed_text_goes_out_once_and_other_bubbles_still_use_the_outbox() {
    let (h, rt, lease_seq) = connected(held()).await;
    answer_with(&h, |method, _| match method {
        "slack/stream_start" => Some(Ok(
            json!({ "channelId": CHANNEL, "ts": "1700000600.000100", "expiresAtMs": 1 }),
        )),
        "slack/stream_append" | "slack/stream_stop" => Some(Ok(json!({ "ok": true }))),
        _ => None,
    });
    let root = "1700000500.000100";
    let thread = ask_bot(&h, &rt, lease_seq, "EvStream1", root).await;
    let item = ItemId::new("item-stream-1");

    say(&h, &thread, &item, "Deploying staging. ").await;
    let start = wait_for(|| h.calls("slack/stream_start").into_iter().next()).await;
    assert_eq!(start["markdownText"], "Deploying staging. ");
    assert_eq!(start["channelId"], CHANNEL);
    assert_eq!(start["threadTs"], root);
    // A channel stream names the person it answers; the main bot posts under its own name.
    assert_eq!(start["recipientTeamId"], "T0123");
    assert_eq!(start["recipientUserId"], "U0ALICE");
    assert!(start.get("username").is_none());

    // Two deltas inside one window are one append.
    say(&h, &thread, &item, "All checks ").await;
    say(&h, &thread, &item, "pass.").await;
    let append = wait_for(|| h.calls("slack/stream_append").into_iter().next()).await;
    assert_eq!(append["markdownText"], "All checks pass.");
    assert_eq!(append["ts"], "1700000600.000100");

    let full = "Deploying staging. All checks pass.";
    complete(&h, &thread, &item, full).await;
    let stop = wait_for(|| h.calls("slack/stream_stop").into_iter().next()).await;
    assert_eq!(stop["ts"], "1700000600.000100");
    assert_eq!(
        h.calls("slack/stream_append").len(),
        1,
        "nothing was left to append"
    );

    // The run's result repeats the streamed answer: the outbox scan passes it without a post.
    let result_seq = wait_for(|| {
        lines(&h, &thread).into_iter().find_map(|l| match l.event {
            LogEvent::UserNotified(ref n) if n.kind == NotifyKind::Result && n.text == full => {
                Some(l.seq)
            }
            _ => None,
        })
    })
    .await;
    wait_for(|| scanned_past(&rt, &thread, result_seq).then_some(())).await;
    flush_once(&rt, DEFAULT_CONNECTION_ID, lease_seq).await;
    assert_eq!(
        posts_of(&h, full),
        0,
        "the streamed answer is never posted again"
    );
    assert!(
        rt.manager()
            .outbox()
            .list_by_connection(DEFAULT_CONNECTION_ID)
            .unwrap()
            .iter()
            .all(|row| row.text != full)
    );

    // A separate bubble (a draft, a worker's report) still goes through the outbox.
    h.host
        .append(
            &thread,
            vec![LogEvent::UserNotified(UserNotified {
                stall: None,
                run_id: None,
                kind: NotifyKind::Result,
                text: "Here is the draft.".into(),
                source: None,
            })],
        )
        .unwrap();
    scan_thread(&h.host, &rt, thread.as_str()).await;
    flush_once(&rt, DEFAULT_CONNECTION_ID, lease_seq).await;
    wait_for(|| (posts_of(&h, "Here is the draft.") == 1).then_some(())).await;
    h.host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stream_slack_refuses_falls_back_to_the_outbox() {
    let (h, rt, lease_seq) = connected(held()).await;
    answer_with(&h, |method, _| {
        (method == "slack/stream_start").then(|| Err(slack_refusal("not_allowed")))
    });
    let thread = ask_bot(&h, &rt, lease_seq, "EvStream2", "1700000510.000100").await;
    let item = ItemId::new("item-stream-2");
    say(&h, &thread, &item, "Looking into it. ").await;
    wait_for(|| h.calls("slack/stream_start").into_iter().next()).await;
    let full = "Looking into it. The build is green.";
    complete(&h, &thread, &item, full).await;
    let post = wait_for(|| {
        h.calls("slack/post")
            .into_iter()
            .find(|p| p["text"] == full)
    })
    .await;
    assert_eq!(post["useMarkdownBlock"], true);
    assert!(h.calls("slack/stream_stop").is_empty());
    assert!(
        !rt.agent.stream_ok(DEFAULT_CONNECTION_ID),
        "the workspace is not asked to stream again"
    );
    // Still exactly one post once the outbox settled.
    wait_for(|| {
        rt.manager()
            .outbox()
            .list_by_connection(DEFAULT_CONNECTION_ID)
            .unwrap()
            .into_iter()
            .find(|r| r.text == full && r.status == SlackOutboxStatus::Delivered)
    })
    .await;
    assert_eq!(posts_of(&h, full), 1);
    h.host.shutdown().await;
}

fn stop_event(lease_seq: u64, root: &str, user: &str) -> SlackBridgeEvent {
    SlackBridgeEvent::Sidecar {
        connection_id: DEFAULT_CONNECTION_ID.into(),
        event: json!({
            "type": "agent_session_stopped",
            "connectionId": DEFAULT_CONNECTION_ID,
            "leaseSeq": lease_seq,
            "teamId": "T0123",
            "channelId": CHANNEL,
            "threadTs": root,
            "userId": user,
            "eventId": format!("EvStop-{user}"),
            "streamingMessageTs": [],
        }),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stop_in_slack_interrupts_the_run_only_for_an_allowed_person() {
    let (h, rt, lease_seq) = connected(held()).await;
    let root = "1700000700.000100";
    let thread = ask_bot(&h, &rt, lease_seq, "EvStop1", root).await;
    turn_of(&h, &thread).await;
    let active = |h: &Harness| {
        h.host
            .inner
            .store
            .card(&thread)
            .and_then(|c| c.active_run_id)
    };
    wait_for(|| active(&h)).await;

    // Linked policy: an unlinked person's Stop changes nothing.
    h.emit(stop_event(lease_seq, root, "U0STRANGER"));
    // A Stop from an older lease's bridge changes nothing either.
    h.emit(stop_event(lease_seq + 7, root, "U0ALICE"));
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(active(&h).is_some(), "the run still runs");
    assert!(h.engine.active_turn(&thread).is_some());

    h.emit(stop_event(lease_seq, root, "U0ALICE"));
    wait_for(|| active(&h).is_none().then_some(())).await;
    let finished = lines(&h, &thread)
        .into_iter()
        .find_map(|l| match l.event {
            LogEvent::RunFinished(f) => Some(f),
            _ => None,
        })
        .expect("run.finished");
    assert_eq!(finished.outcome, RunOutcome::Interrupted);
    assert_eq!(
        finished.stopped_by,
        Some(goat2_contracts::StoppedBy::Person)
    );
    let idle = wait_for(|| {
        h.calls("slack/set_status")
            .into_iter()
            .find(|p| p["status"] == "active")
    })
    .await;
    assert_eq!(idle["threadTs"], root);
    h.host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn opened_surfaces_get_four_prompts_where_slack_wants_them() {
    let (h, _rt, lease_seq) = connected(FakeScript::default()).await;
    let surface = |surface: &str, user: &str, thread_ts: Option<&str>, lease: u64| {
        let mut event = json!({
            "type": "surface_opened",
            "surface": surface,
            "connectionId": DEFAULT_CONNECTION_ID,
            "leaseSeq": lease,
            "teamId": "T0123",
            "channelId": "D0ALICE01",
            "userId": user,
            "eventId": format!("EvSurface-{surface}-{user}"),
        });
        if let Some(ts) = thread_ts {
            event["threadTs"] = json!(ts);
        }
        SlackBridgeEvent::Sidecar {
            connection_id: DEFAULT_CONNECTION_ID.into(),
            event,
        }
    };
    h.emit(surface("agent_messages_tab", "U0ALICE", None, lease_seq));
    let tab = wait_for(|| h.calls("slack/set_suggested_prompts").into_iter().next()).await;
    assert_eq!(tab["channelId"], "D0ALICE01");
    assert!(
        tab.get("threadTs").is_none(),
        "the Messages tab takes no thread"
    );
    assert_eq!(tab["prompts"].as_array().unwrap().len(), 4);
    assert!(tab["prompts"][0]["title"].is_string() && tab["prompts"][0]["message"].is_string());

    h.emit(surface(
        "assistant_thread",
        "U0ALICE",
        Some("1700000900.000100"),
        lease_seq,
    ));
    let thread = wait_for(|| h.calls("slack/set_suggested_prompts").into_iter().nth(1)).await;
    assert_eq!(thread["threadTs"], "1700000900.000100");

    h.emit(surface("agent_messages_tab", "U0STRANGER", None, lease_seq));
    h.emit(surface(
        "agent_messages_tab",
        "U0ALICE",
        None,
        lease_seq + 3,
    ));
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(h.calls("slack/set_suggested_prompts").len(), 2);
    h.host.shutdown().await;
}

fn click(
    lease_seq: u64,
    user: &str,
    action: &str,
    value: &str,
    thread_ts: &str,
    message_ts: &str,
) -> SlackBridgeEvent {
    SlackBridgeEvent::Sidecar {
        connection_id: DEFAULT_CONNECTION_ID.into(),
        event: json!({
            "type": "interaction",
            "kind": "block_actions",
            "connectionId": DEFAULT_CONNECTION_ID,
            "leaseSeq": lease_seq,
            "envelopeId": format!("env-{user}-{action}"),
            "teamId": "T0123",
            "userId": user,
            "channelId": CHANNEL,
            "messageTs": message_ts,
            "threadTs": thread_ts,
            "actionId": action,
            "value": value,
            "triggerId": "trigger-1",
        }),
    }
}

fn open_requests(h: &Harness, thread: &ThreadId) -> Vec<String> {
    h.host
        .inner
        .store
        .fold(thread)
        .map(|f| {
            f.open_requests
                .iter()
                .map(|r| r.request_id.as_str().to_owned())
                .collect()
        })
        .unwrap_or_default()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_approval_card_is_answered_once_by_an_allowed_person_in_its_own_thread() {
    let (h, rt, lease_seq) = connected(held()).await;
    let root = "1700000800.000100";
    let thread = ask_bot(&h, &rt, lease_seq, "EvCard1", root).await;
    let turn_id = turn_of(&h, &thread).await;
    assert!(h.engine.emit(
        &thread,
        EngineEvent::RequestOpened {
            turn_id,
            key: "k-approve".into(),
            item_id: None,
            kind: RequestKind::Approval,
            summary: "Run deploy.sh on staging".into(),
            item: None,
        },
    ));
    let card = wait_for(|| {
        h.calls("slack/post")
            .into_iter()
            .find(|p| p.get("blocks").is_some())
    })
    .await;
    assert_eq!(card["replyAddress"]["threadTs"], root);
    assert!(
        card["blocks"][0]["text"]["text"]
            .as_str()
            .unwrap()
            .contains("Run deploy.sh on staging")
    );
    let buttons = card["blocks"][1]["elements"].as_array().unwrap().clone();
    let ids: Vec<&str> = buttons
        .iter()
        .map(|b| b["action_id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["goat_request_approve", "goat_request_deny"]);
    let value = buttons[0]["value"].as_str().unwrap().to_owned();
    let request_id = serde_json::from_str::<Value>(&value).unwrap()["r"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(
        open_requests(&h, &thread),
        std::slice::from_ref(&request_id)
    );
    let card_ts = "1700000500.000100";
    wait_for(|| rt.agent.card(&request_id)).await;

    // Refused without a trace: an unlinked person, a click from another thread, an older lease.
    h.emit(click(
        lease_seq,
        "U0STRANGER",
        "goat_request_approve",
        &value,
        root,
        card_ts,
    ));
    h.emit(click(
        lease_seq,
        "U0ALICE",
        "goat_request_approve",
        &value,
        "1700000999.000100",
        card_ts,
    ));
    h.emit(click(
        lease_seq + 5,
        "U0ALICE",
        "goat_request_approve",
        &value,
        root,
        card_ts,
    ));
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(h.calls("slack/update_message").is_empty());
    assert_eq!(
        open_requests(&h, &thread),
        std::slice::from_ref(&request_id)
    );

    h.emit(click(
        lease_seq,
        "U0ALICE",
        "goat_request_approve",
        &value,
        root,
        card_ts,
    ));
    let update = wait_for(|| h.calls("slack/update_message").into_iter().next()).await;
    assert_eq!(update["channelId"], CHANNEL);
    assert_eq!(update["ts"], card_ts);
    assert!(
        update["text"]
            .as_str()
            .unwrap()
            .contains("Approved by <@U0ALICE>"),
        "{update}"
    );
    assert!(
        update["blocks"]
            .as_array()
            .unwrap()
            .iter()
            .all(|b| b["type"] != "actions"),
        "the buttons are gone"
    );
    wait_for(|| open_requests(&h, &thread).is_empty().then_some(())).await;
    let resolved = lines(&h, &thread)
        .into_iter()
        .find_map(|l| match l.event {
            LogEvent::RequestResolved(r) => Some(r),
            _ => None,
        })
        .unwrap();
    assert_eq!(resolved.request_id.as_str(), request_id);
    assert_eq!(resolved.outcome, RequestOutcome::Accept);

    // A second click on the settled card does nothing.
    h.emit(click(
        lease_seq,
        "U0ALICE",
        "goat_request_deny",
        &value,
        root,
        card_ts,
    ));
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(h.calls("slack/update_message").len(), 1);
    h.host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn approval_cards_omit_and_refuse_session_grant_when_disallowed() {
    let (h, rt, lease_seq) = connected(held()).await;

    // 1. Engine approval whose ApprovalRequest.options explicitly excludes AcceptForSession.
    let root_opts = "1700000801.000100";
    let thread_opts = ask_bot(&h, &rt, lease_seq, "EvCardNoSess1", root_opts).await;
    let turn_id = turn_of(&h, &thread_opts).await;
    let item_id = ItemId::new("item-approval-no-session");
    let mut item = assistant_item(&thread_opts, &item_id, &turn_id, "");
    item.body = TurnItemBody::ApprovalRequest {
        request_id: RequestId::new("rq-no-session"),
        request_kind: goat2_contracts::ProviderRequestKind::McpElicitation,
        prompt: Some("Approve single MCP action".into()),
        reason: None,
        options: Some(vec![
            goat2_contracts::ApprovalOption {
                decision: goat2_contracts::ApprovalDecision::Accept,
                label: "Approve".into(),
                warning: None,
            },
            goat2_contracts::ApprovalOption {
                decision: goat2_contracts::ApprovalDecision::Decline,
                label: "Decline".into(),
                warning: None,
            },
        ]),
    };
    assert!(h.engine.emit(
        &thread_opts,
        EngineEvent::RequestOpened {
            turn_id,
            key: "k-no-session".into(),
            item_id: Some(item_id),
            kind: RequestKind::Approval,
            summary: "Approve single MCP action".into(),
            item: Some(Box::new(item)),
        },
    ));
    let card_opts = wait_for(|| {
        h.calls("slack/post")
            .into_iter()
            .find(|p| p.get("blocks").is_some() && p["replyAddress"]["threadTs"] == root_opts)
    })
    .await;
    let buttons = card_opts["blocks"][1]["elements"].as_array().unwrap();
    let ids: Vec<&str> = buttons
        .iter()
        .map(|b| b["action_id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["goat_request_approve", "goat_request_deny"]);
    let value_opts = buttons[0]["value"].as_str().unwrap().to_owned();
    let req_opts = serde_json::from_str::<Value>(&value_opts).unwrap()["r"]
        .as_str()
        .unwrap()
        .to_owned();
    wait_for(|| rt.agent.card(&req_opts)).await;

    // A forged AcceptForSession click is refused without marking the open request stale.
    let card_ts = "1700000500.000100";
    h.emit(click(
        lease_seq,
        "U0ALICE",
        "goat_request_approve_session",
        &value_opts,
        root_opts,
        card_ts,
    ));
    tokio::time::sleep(Duration::from_millis(350)).await;
    assert!(
        h.calls("slack/update_message").is_empty(),
        "disallowed session click must not mark card stale or resolve it"
    );
    assert_eq!(
        open_requests(&h, &thread_opts),
        std::slice::from_ref(&req_opts)
    );

    // Standard single-call Approve still resolves cleanly.
    h.emit(click(
        lease_seq,
        "U0ALICE",
        "goat_request_approve",
        &value_opts,
        root_opts,
        card_ts,
    ));
    wait_for(|| open_requests(&h, &thread_opts).is_empty().then_some(())).await;
    let resolved_opts = lines(&h, &thread_opts)
        .into_iter()
        .find_map(|l| match l.event {
            LogEvent::RequestResolved(r) if r.request_id.as_str() == req_opts => Some(r),
            _ => None,
        })
        .unwrap();
    assert_eq!(resolved_opts.outcome, RequestOutcome::Accept);

    // 2. Code-cell approval (`code_cell_approval: Some(...)`) also omits & refuses session grant.
    let root_cell = "1700000802.000100";
    let thread_cell = ask_bot(&h, &rt, lease_seq, "EvCardNoSess2", root_cell).await;
    let req_cell_id = RequestId::new("req-code-cell-1");
    let opened_cell: goat2_contracts::RequestOpened = serde_json::from_value(json!({
        "requestId": req_cell_id.as_str(),
        "kind": "approval",
        "summary": "Run single code cell action",
        "codeCellApproval": {
            "cellId": "cell-1",
            "lineageId": "lin-1",
            "blockedStep": 1,
            "blockedPath": "goat_run"
        }
    }))
    .unwrap();
    h.host
        .inner
        .store
        .append(&thread_cell, vec![LogEvent::RequestOpened(opened_cell)])
        .unwrap();
    super::super::flow::scan_thread(&h.host, &rt, thread_cell.as_str()).await;

    let card_cell = wait_for(|| {
        h.calls("slack/post")
            .into_iter()
            .find(|p| p.get("blocks").is_some() && p["replyAddress"]["threadTs"] == root_cell)
    })
    .await;
    let cell_buttons = card_cell["blocks"][1]["elements"].as_array().unwrap();
    let cell_ids: Vec<&str> = cell_buttons
        .iter()
        .map(|b| b["action_id"].as_str().unwrap())
        .collect();
    assert_eq!(cell_ids, ["goat_request_approve", "goat_request_deny"]);
    let value_cell = cell_buttons[0]["value"].as_str().unwrap().to_owned();
    wait_for(|| rt.agent.card(req_cell_id.as_str())).await;

    let updates_before = h.calls("slack/update_message").len();
    h.emit(click(
        lease_seq,
        "U0ALICE",
        "goat_request_approve_session",
        &value_cell,
        root_cell,
        card_ts,
    ));
    tokio::time::sleep(Duration::from_millis(350)).await;
    assert_eq!(
        h.calls("slack/update_message").len(),
        updates_before,
        "code_cell_approval session click must be refused rather than overwriting card as stale"
    );
    assert_eq!(
        open_requests(&h, &thread_cell),
        vec![req_cell_id.as_str().to_owned()]
    );

    h.emit(click(
        lease_seq,
        "U0ALICE",
        "goat_request_approve",
        &value_cell,
        root_cell,
        card_ts,
    ));
    wait_for(|| open_requests(&h, &thread_cell).is_empty().then_some(())).await;
    let resolved_cell = lines(&h, &thread_cell)
        .into_iter()
        .find_map(|l| match l.event {
            LogEvent::RequestResolved(r) if r.request_id == req_cell_id => Some(r),
            _ => None,
        })
        .unwrap();
    assert_eq!(resolved_cell.outcome, RequestOutcome::Accept);

    h.host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_question_card_answers_with_the_chosen_option() {
    let (h, rt, lease_seq) = connected(held()).await;
    let root = "1700000810.000100";
    let thread = ask_bot(&h, &rt, lease_seq, "EvCard2", root).await;
    let turn_id = turn_of(&h, &thread).await;
    let item_id = ItemId::new("item-question-1");
    let mut item = assistant_item(&thread, &item_id, &turn_id, "");
    item.body = TurnItemBody::UserInputRequest {
        request_id: RequestId::new("rq-question-1"),
        questions: vec![UserInputQuestion {
            id: "release".into(),
            header: "Release".into(),
            question: "Ship it now?".into(),
            options: ["Ship", "Hold"]
                .into_iter()
                .map(|label| UserInputOption {
                    label: label.into(),
                    description: String::new(),
                    value: None,
                    preview: None,
                })
                .collect(),
            multi_select: None,
            allow_custom_answer: None,
            initial_answer: None,
            required: None,
        }],
        restart_message_eligible: None,
    };
    assert!(h.engine.emit(
        &thread,
        EngineEvent::RequestOpened {
            turn_id,
            key: "k-question".into(),
            item_id: Some(item_id),
            kind: RequestKind::Question,
            summary: "Ship it now?".into(),
            item: Some(Box::new(item)),
        },
    ));
    let card = wait_for(|| {
        h.calls("slack/post")
            .into_iter()
            .find(|p| p.get("blocks").is_some())
    })
    .await;
    let buttons = card["blocks"][1]["elements"].as_array().unwrap().clone();
    let labels: Vec<&str> = buttons
        .iter()
        .map(|b| b["text"]["text"].as_str().unwrap())
        .collect();
    assert_eq!(labels, ["Ship", "Hold"]);
    assert_eq!(buttons[1]["action_id"], "goat_request_option_2");
    let hold = buttons[1]["value"].as_str().unwrap().to_owned();
    h.emit(click(
        lease_seq,
        "U0ALICE",
        "goat_request_option_2",
        &hold,
        root,
        "1700000500.000100",
    ));
    let update = wait_for(|| h.calls("slack/update_message").into_iter().next()).await;
    assert!(
        update["text"].as_str().unwrap().contains("*Hold*"),
        "{update}"
    );
    let resolved = wait_for(|| {
        lines(&h, &thread).into_iter().find_map(|l| match l.event {
            LogEvent::RequestResolved(r) => Some(r),
            _ => None,
        })
    })
    .await;
    assert_eq!(resolved.outcome, RequestOutcome::Answered);
    assert_eq!(resolved.answers.unwrap()["release"], "Hold");
    h.host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn approval_cards_fail_closed_without_explicit_session_option_and_allow_when_offered() {
    let (h, rt, lease_seq) = connected(held()).await;
    let card_ts = "1700000500.000100";

    // 1. Item-less approval (e.g., CUA sensitive action / human-pause resume / TCC ask):
    //    omits `goat_request_approve_session` and refuses forged session-grant click.
    let root_none = "1700000811.000100";
    let thread_none = ask_bot(&h, &rt, lease_seq, "EvSessNone", root_none).await;
    let turn_none = turn_of(&h, &thread_none).await;
    assert!(h.engine.emit(
        &thread_none,
        EngineEvent::RequestOpened {
            turn_id: turn_none,
            key: "k-cua-sensitive".into(),
            item_id: None,
            kind: RequestKind::Approval,
            summary: "Confirm sensitive desktop action".into(),
            item: None,
        },
    ));
    let card_none = wait_for(|| {
        h.calls("slack/post")
            .into_iter()
            .find(|p| p.get("blocks").is_some() && p["replyAddress"]["threadTs"] == root_none)
    })
    .await;
    let none_buttons = card_none["blocks"][1]["elements"].as_array().unwrap();
    let none_ids: Vec<&str> = none_buttons
        .iter()
        .map(|b| b["action_id"].as_str().unwrap())
        .collect();
    assert_eq!(none_ids, ["goat_request_approve", "goat_request_deny"]);
    let none_value = none_buttons[0]["value"].as_str().unwrap().to_owned();
    let none_req = serde_json::from_str::<Value>(&none_value).unwrap()["r"]
        .as_str()
        .unwrap()
        .to_owned();
    wait_for(|| rt.agent.card(&none_req)).await;
    h.emit(click(
        lease_seq,
        "U0ALICE",
        "goat_request_approve_session",
        &none_value,
        root_none,
        card_ts,
    ));
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(
        open_requests(&h, &thread_none),
        std::slice::from_ref(&none_req),
        "forged session grant must be refused when item is None"
    );

    // 2. Approval with `options: None` also fails closed.
    let root_no_opts = "1700000812.000100";
    let thread_no_opts = ask_bot(&h, &rt, lease_seq, "EvSessNoOpts", root_no_opts).await;
    let turn_no_opts = turn_of(&h, &thread_no_opts).await;
    let no_opts_item_id = ItemId::new("item-approval-options-none");
    let mut no_opts_item = assistant_item(&thread_no_opts, &no_opts_item_id, &turn_no_opts, "");
    no_opts_item.body = TurnItemBody::ApprovalRequest {
        request_id: RequestId::new("rq-options-none"),
        request_kind: goat2_contracts::ProviderRequestKind::Permission,
        prompt: Some("Grant Accessibility permission".into()),
        reason: None,
        options: None,
    };
    assert!(h.engine.emit(
        &thread_no_opts,
        EngineEvent::RequestOpened {
            turn_id: turn_no_opts,
            key: "k-tcc".into(),
            item_id: Some(no_opts_item_id),
            kind: RequestKind::Approval,
            summary: "Grant Accessibility permission".into(),
            item: Some(Box::new(no_opts_item)),
        },
    ));
    let card_no_opts = wait_for(|| {
        h.calls("slack/post")
            .into_iter()
            .find(|p| p.get("blocks").is_some() && p["replyAddress"]["threadTs"] == root_no_opts)
    })
    .await;
    let no_opts_ids: Vec<&str> = card_no_opts["blocks"][1]["elements"]
        .as_array()
        .unwrap()
        .iter()
        .map(|b| b["action_id"].as_str().unwrap())
        .collect();
    assert_eq!(no_opts_ids, ["goat_request_approve", "goat_request_deny"]);

    // 3. Approval whose options explicitly include `AcceptForSession` exposes and resolves it.
    let root_allow = "1700000813.000100";
    let thread_allow = ask_bot(&h, &rt, lease_seq, "EvSessAllow", root_allow).await;
    let turn_allow = turn_of(&h, &thread_allow).await;
    let allow_item_id = ItemId::new("item-approval-allow-session");
    let mut allow_item = assistant_item(&thread_allow, &allow_item_id, &turn_allow, "");
    allow_item.body = TurnItemBody::ApprovalRequest {
        request_id: RequestId::new("rq-allow-session"),
        request_kind: goat2_contracts::ProviderRequestKind::Command,
        prompt: Some("Run cargo test".into()),
        reason: None,
        options: Some(vec![
            goat2_contracts::ApprovalOption {
                decision: goat2_contracts::ApprovalDecision::Accept,
                label: "Approve".into(),
                warning: None,
            },
            goat2_contracts::ApprovalOption {
                decision: goat2_contracts::ApprovalDecision::AcceptForSession,
                label: "Allow for session".into(),
                warning: None,
            },
            goat2_contracts::ApprovalOption {
                decision: goat2_contracts::ApprovalDecision::Decline,
                label: "Decline".into(),
                warning: None,
            },
        ]),
    };
    assert!(h.engine.emit(
        &thread_allow,
        EngineEvent::RequestOpened {
            turn_id: turn_allow,
            key: "k-allow-session".into(),
            item_id: Some(allow_item_id),
            kind: RequestKind::Approval,
            summary: "Run cargo test".into(),
            item: Some(Box::new(allow_item)),
        },
    ));
    let card_allow = wait_for(|| {
        h.calls("slack/post")
            .into_iter()
            .find(|p| p.get("blocks").is_some() && p["replyAddress"]["threadTs"] == root_allow)
    })
    .await;
    let allow_buttons = card_allow["blocks"][1]["elements"].as_array().unwrap();
    let allow_ids: Vec<&str> = allow_buttons
        .iter()
        .map(|b| b["action_id"].as_str().unwrap())
        .collect();
    assert_eq!(
        allow_ids,
        [
            "goat_request_approve",
            "goat_request_approve_session",
            "goat_request_deny"
        ]
    );
    let allow_value = allow_buttons[1]["value"].as_str().unwrap().to_owned();
    let allow_req = serde_json::from_str::<Value>(&allow_value).unwrap()["r"]
        .as_str()
        .unwrap()
        .to_owned();
    wait_for(|| rt.agent.card(&allow_req)).await;
    h.emit(click(
        lease_seq,
        "U0ALICE",
        "goat_request_approve_session",
        &allow_value,
        root_allow,
        card_ts,
    ));
    wait_for(|| open_requests(&h, &thread_allow).is_empty().then_some(())).await;
    let resolved_allow = lines(&h, &thread_allow)
        .into_iter()
        .find_map(|l| match l.event {
            LogEvent::RequestResolved(r) if r.request_id.as_str() == allow_req => Some(r),
            _ => None,
        })
        .unwrap();
    assert_eq!(resolved_allow.outcome, RequestOutcome::AcceptForSession);
    h.host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn non_single_choice_questions_post_needs_you_in_goat_fallback_cards() {
    let (h, rt, lease_seq) = connected(held()).await;

    let opt = |label: &str| UserInputOption {
        label: label.into(),
        description: String::new(),
        value: None,
        preview: None,
    };

    let cases: Vec<(&str, &str, &str, &str, Vec<UserInputQuestion>)> = vec![
        (
            "EvQMulti",
            "1700000821.000100",
            "req-q-multi",
            "Release checklist",
            vec![
                UserInputQuestion {
                    id: "q1".into(),
                    header: "Target".into(),
                    question: "Which environment?".into(),
                    options: vec![opt("Staging"), opt("Prod")],
                    multi_select: None,
                    allow_custom_answer: None,
                    initial_answer: None,
                    required: None,
                },
                UserInputQuestion {
                    id: "q2".into(),
                    header: "Notify".into(),
                    question: "Notify team?".into(),
                    options: vec![opt("Yes"), opt("No")],
                    multi_select: None,
                    allow_custom_answer: None,
                    initial_answer: None,
                    required: None,
                },
            ],
        ),
        (
            "EvQMultiSel",
            "1700000822.000100",
            "req-q-multiselect",
            "Pick deployment regions",
            vec![UserInputQuestion {
                id: "regions".into(),
                header: "Regions".into(),
                question: "Pick deployment regions".into(),
                options: vec![opt("us-east"), opt("eu-west")],
                multi_select: Some(true),
                allow_custom_answer: None,
                initial_answer: None,
                required: None,
            }],
        ),
        (
            "EvQFreeText",
            "1700000823.000100",
            "req-q-freetext",
            "Provide staging URL",
            vec![UserInputQuestion {
                id: "url".into(),
                header: "URL".into(),
                question: "Enter the custom staging base URL".into(),
                options: Vec::new(),
                multi_select: None,
                allow_custom_answer: Some(true),
                initial_answer: None,
                required: None,
            }],
        ),
    ];

    for (ev_id, root, req_id, summary, questions) in cases {
        let thread = ask_bot(&h, &rt, lease_seq, ev_id, root).await;
        let turn_id = turn_of(&h, &thread).await;
        let item_id = ItemId::new(format!("item-{req_id}"));
        let mut item = assistant_item(&thread, &item_id, &turn_id, "");
        item.body = TurnItemBody::UserInputRequest {
            request_id: RequestId::new(req_id),
            questions,
            restart_message_eligible: None,
        };
        let opened: goat2_contracts::RequestOpened = serde_json::from_value(json!({
            "requestId": req_id,
            "itemId": item_id.as_str(),
            "kind": "question",
            "summary": summary,
            "context": "Thread context for GOAT",
            "item": item,
        }))
        .unwrap();
        h.host
            .inner
            .store
            .append(&thread, vec![LogEvent::RequestOpened(opened)])
            .unwrap();
        super::super::flow::scan_thread(&h.host, &rt, thread.as_str()).await;

        let card = wait_for(|| {
            h.calls("slack/post")
                .into_iter()
                .find(|p| p.get("blocks").is_some() && p["replyAddress"]["threadTs"] == root)
        })
        .await;
        assert!(
            card["text"]
                .as_str()
                .unwrap()
                .starts_with("Needs you in GOAT:"),
            "fallback text must indicate GOAT handoff: {card}"
        );
        let blocks = card["blocks"].as_array().unwrap();
        assert_eq!(
            blocks.len(),
            1,
            "fallback question card must have no action buttons: {card}"
        );
        let body = blocks[0]["text"]["text"].as_str().unwrap();
        assert!(body.contains("*Needs you in GOAT*"), "{body}");
        assert!(body.contains(summary), "{body}");
        assert!(body.contains("Thread context for GOAT"), "{body}");
        wait_for(|| rt.agent.card(req_id)).await;

        // Forged Slack option click on a non-single-choice question must be refused.
        let forged = json!({ "r": req_id, "q": "q1", "c": 0 }).to_string();
        h.emit(click(
            lease_seq,
            "U0ALICE",
            "goat_request_option_1",
            &forged,
            root,
            "1700000500.000100",
        ));
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(
            open_requests(&h, &thread),
            vec![req_id.to_owned()],
            "forged click must not resolve non-single-choice question"
        );
    }

    h.host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn list_channels_needs_a_running_bridge_and_returns_what_the_bot_sees() {
    let h = harness().await;
    let refused = handle_command(
        &h.host,
        SlackChannelOp::ListChannels {
            connection_id: None,
        },
    )
    .await
    .unwrap_err();
    assert_eq!(refused.reason, Reason::NotAvailable.as_str());

    handle_command(&h.host, configure(true)).await.unwrap();
    answer_with(&h, |method, _| {
        (method == "slack/list_channels").then(|| {
            Ok(json!({
                "channels": [
                    { "id": "C0GENERAL1", "name": "general", "isPrivate": false, "isMember": true },
                    { "id": "G0SECRET01", "name": "launch", "isPrivate": true, "isMember": false },
                ],
                "truncated": false,
            }))
        })
    });
    let listed = slack(
        handle_command(
            &h.host,
            SlackChannelOp::ListChannels {
                connection_id: None,
            },
        )
        .await
        .unwrap(),
    );
    let channels = listed.channels.expect("channels");
    assert_eq!(channels.len(), 2);
    assert_eq!(channels[0].id, "C0GENERAL1");
    assert!(channels[0].is_member && !channels[0].is_private);
    assert_eq!(channels[1].name, "launch");
    assert!(channels[1].is_private && !channels[1].is_member);
    assert!(listed.config.is_some());
    let call = h.calls("slack/list_channels").pop().unwrap();
    assert_eq!(call["connectionId"], DEFAULT_CONNECTION_ID);
    assert!(call["leaseSeq"].as_u64().is_some());
    assert!(
        call.get("botToken").is_none(),
        "the token stays in the helper"
    );
    h.host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_bound_bots_reply_carries_its_name_and_falls_back_without_customize() {
    let (h, rt, lease_seq) = connected(FakeScript::default()).await;
    rt.agent
        .set_bot_name("thr_slack_named", Some("Deploy Bot".into()));
    answer_with(&h, |method, params| {
        (method == "slack/post" && params.get("username").is_some()).then(|| {
            Ok(json!({ "outcome": "permanent", "code": "missing_scope", "message": "missing_scope" }))
        })
    });
    let entry = |key: &str| SlackOutboxEntry {
        outbox_id: "outbox-1".into(),
        connection_id: DEFAULT_CONNECTION_ID.into(),
        idempotency_key: key.into(),
        lease_seq,
        reply_address: goat2_contracts::ReplyAddress {
            channel_id: CHANNEL.into(),
            thread_ts: Some("1700001000.000100".into()),
            team_id: Some("T0123".into()),
            reply_broadcast: false,
        },
        text: "Deployed.".into(),
        status: SlackOutboxStatus::Pending,
        attempts: 0,
        max_attempts: 5,
        next_attempt_at_ms: 0,
        created_at_ms: 0,
        updated_at_ms: 0,
        last_error: None,
        slack_message_ts: None,
    };
    let first = super::super::post(
        &rt.slot,
        &rt.agent,
        DEFAULT_CONNECTION_ID,
        lease_seq,
        &entry("notify:thr_slack_named:7"),
    )
    .await;
    assert!(
        matches!(first, SlackDeliveryResult::Delivered { .. }),
        "{first:?}"
    );
    let posts = h.calls("slack/post");
    assert_eq!(posts.len(), 2);
    assert_eq!(posts[0]["username"], "Deploy Bot");
    assert!(
        posts[0]["iconUrl"]
            .as_str()
            .unwrap()
            .starts_with("https://")
    );
    assert_eq!(posts[0]["text"], "Deployed.");
    assert!(posts[1].get("username").is_none());
    assert_eq!(posts[1]["text"], "Deploy Bot: Deployed.");
    assert!(!rt.agent.customize_ok(DEFAULT_CONNECTION_ID));

    // Known now: the name goes before the text at once; the main bot's rows stay as they are.
    super::super::post(
        &rt.slot,
        &rt.agent,
        DEFAULT_CONNECTION_ID,
        lease_seq,
        &entry("notify:thr_slack_named:8"),
    )
    .await;
    super::super::post(
        &rt.slot,
        &rt.agent,
        DEFAULT_CONNECTION_ID,
        lease_seq,
        &entry("notify:thr_other:9"),
    )
    .await;
    let posts = h.calls("slack/post");
    assert_eq!(posts.len(), 4);
    assert_eq!(posts[2]["text"], "Deploy Bot: Deployed.");
    assert_eq!(posts[3]["text"], "Deployed.");
    assert!(posts[2..].iter().all(|p| p.get("username").is_none()));
    h.host.shutdown().await;
}

/// A stream's record survives a restart of the Slack runtime: the result line of a run whose
/// stream Slack fully confirmed is not posted; a run whose stream was cut short (its last chunk
/// unconfirmed when the host went down) gets only the unconfirmed rest; another run's line is
/// posted whole.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_streamed_answer_is_not_posted_again_after_a_restart() {
    let (h, rt, lease_seq) = connected(held()).await;
    let thread = ask_bot(&h, &rt, lease_seq, "EvRestart1", "1700001100.000100").await;
    turn_of(&h, &thread).await;
    let run = h
        .host
        .inner
        .store
        .card(&thread)
        .and_then(|c| c.active_run_id)
        .expect("active run");
    let now = super::super::now_ms();
    rt.conversations()
        .begin_streamed(
            thread.as_str(),
            run.as_str(),
            "Deployed to staging.",
            20,
            now,
            60_000,
        )
        .unwrap();
    rt.conversations()
        .begin_streamed(
            thread.as_str(),
            "run_cut",
            "Rolled back staging.",
            12,
            now,
            60_000,
        )
        .unwrap();

    // The runtime starts over on the same data folder (its memory is gone).
    let factory: TransportFactory = {
        let helper = h.helper.clone();
        let events = h.events.clone();
        Arc::new(move |tx| {
            *events.lock().unwrap() = Some(tx);
            Ok(helper.clone() as Arc<dyn SlackTransport>)
        })
    };
    let rt = install(&h.host, Some(factory)).expect("slack runtime reopens");
    let lease_seq = wait_for(|| rt.running_lease(DEFAULT_CONNECTION_ID)).await;
    let notified = |run_id: Option<goat2_contracts::RunId>, text: &str| {
        LogEvent::UserNotified(UserNotified {
            stall: None,
            run_id,
            kind: NotifyKind::Result,
            text: text.into(),
            source: None,
        })
    };
    h.host
        .append(
            &thread,
            vec![
                notified(Some(run.clone()), "Deployed to staging."),
                notified(
                    Some(goat2_contracts::RunId::new("run_other")),
                    "Deployed to staging.",
                ),
                notified(
                    Some(goat2_contracts::RunId::new("run_cut")),
                    "Rolled back staging.",
                ),
            ],
        )
        .unwrap();
    scan_thread(&h.host, &rt, thread.as_str()).await;
    flush_once(&rt, DEFAULT_CONNECTION_ID, lease_seq).await;
    wait_for(|| (posts_of(&h, "Deployed to staging.") == 1).then_some(())).await;
    wait_for(|| (posts_of(&h, "staging.") == 1).then_some(())).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(
        posts_of(&h, "Deployed to staging."),
        1,
        "only the other run's line"
    );
    assert_eq!(
        posts_of(&h, "Rolled back staging."),
        0,
        "never what Slack confirmed"
    );
    assert!(
        rt.conversations()
            .streamed(thread.as_str())
            .unwrap()
            .is_empty(),
        "the record went with the line it covered"
    );
    h.host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_card_that_never_reached_slack_is_posted_by_the_next_scan() {
    let (h, rt, lease_seq) = connected(held()).await;
    let failures = Arc::new(std::sync::atomic::AtomicUsize::new(1));
    let left = failures.clone();
    answer_with(&h, move |method, params| {
        (method == "slack/post"
            && params.get("blocks").is_some()
            && left
                .fetch_update(
                    std::sync::atomic::Ordering::SeqCst,
                    std::sync::atomic::Ordering::SeqCst,
                    |n| n.checked_sub(1),
                )
                .is_ok())
        .then(|| Err(SlackTransportError::NotSent("helper restarting".into())))
    });
    let thread = ask_bot(&h, &rt, lease_seq, "EvCard3", "1700001200.000100").await;
    let turn_id = turn_of(&h, &thread).await;
    h.engine.emit(
        &thread,
        EngineEvent::RequestOpened {
            turn_id,
            key: "k-retry".into(),
            item_id: None,
            kind: RequestKind::Approval,
            summary: "Restart the worker".into(),
            item: None,
        },
    );
    let cards = |h: &Harness| {
        h.calls("slack/post")
            .into_iter()
            .filter(|p| p.get("blocks").is_some())
            .count()
    };
    wait_for(|| (cards(&h) >= 1).then_some(())).await;
    let request_id = wait_for(|| open_requests(&h, &thread).pop()).await;
    // Nothing else changes in the conversation: the card's own backoff posts it again.
    wait_for(|| rt.agent.card(&request_id)).await;
    assert_eq!(
        failures.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "the first post failed"
    );
    assert_eq!(cards(&h), 2, "the post that never left, then the card");
    // Posted once now: later scans leave it.
    scan_thread(&h.host, &rt, thread.as_str()).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(cards(&h), 2);
    h.host.shutdown().await;
}

/// A card still open when the Slack runtime restarts is the card already in Slack: the new runtime
/// takes it back from the durable record (its ts, so settling it still clears its buttons) and
/// never posts a second one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_open_requests_card_is_not_posted_again_after_a_restart() {
    let (h, rt, lease_seq) = connected(held()).await;
    let posted = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let count = posted.clone();
    answer_with(&h, move |method, params| {
        (method == "slack/post" && params.get("blocks").is_some()).then(|| {
            let n = count.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
            Ok(json!({ "outcome": "delivered", "ts": format!("1700002000.00000{n}") }))
        })
    });
    let thread = ask_bot(&h, &rt, lease_seq, "EvCardRestart", "1700002000.000100").await;
    let turn_id = turn_of(&h, &thread).await;
    h.engine.emit(
        &thread,
        EngineEvent::RequestOpened {
            turn_id,
            key: "k-restart".into(),
            item_id: None,
            kind: RequestKind::Approval,
            summary: "Restart the worker".into(),
            item: None,
        },
    );
    let request_id = wait_for(|| open_requests(&h, &thread).pop()).await;
    wait_for(|| rt.agent.card(&request_id)).await;

    // The runtime starts over on the same data folder (its memory is gone).
    let factory: TransportFactory = {
        let helper = h.helper.clone();
        let events = h.events.clone();
        Arc::new(move |tx| {
            *events.lock().unwrap() = Some(tx);
            Ok(helper.clone() as Arc<dyn SlackTransport>)
        })
    };
    let rt = install(&h.host, Some(factory)).expect("slack runtime reopens");
    wait_for(|| rt.running_lease(DEFAULT_CONNECTION_ID)).await;
    scan_thread(&h.host, &rt, thread.as_str()).await;
    let card = wait_for(|| rt.agent.card(&request_id)).await;
    assert_eq!(
        posted.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "the card in Slack is not posted twice"
    );
    assert_eq!(card.ts, "1700002000.000001", "the card Slack already has");
    h.host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_bound_bots_card_falls_back_to_its_name_before_the_text_without_customize() {
    let (h, rt, lease_seq) = connected(held()).await;
    answer_with(&h, |method, params| {
        (method == "slack/post" && params.get("username").is_some()).then(|| {
            Ok(json!({ "outcome": "permanent", "code": "missing_scope", "message": "missing_scope" }))
        })
    });
    let thread = ask_bot(&h, &rt, lease_seq, "EvCard4", "1700001300.000100").await;
    let request: goat2_contracts::RequestOpened = serde_json::from_value(json!({
        "requestId": "req_named",
        "runId": null,
        "itemId": null,
        "kind": "approval",
        "summary": "Run the migration",
    }))
    .unwrap();
    let address = goat2_contracts::ReplyAddress {
        channel_id: CHANNEL.into(),
        thread_ts: Some("1700001300.000100".into()),
        team_id: Some("T0123".into()),
        reply_broadcast: false,
    };
    let posted = super::super::agent::post_card(
        &h.host,
        &rt,
        DEFAULT_CONNECTION_ID,
        &thread,
        lease_seq,
        &request,
        None,
        &address,
        Some("Deploy Bot".into()),
    )
    .await;
    assert!(matches!(posted, super::super::agent::CardPost::Posted(_)));
    let posts: Vec<Value> = h
        .calls("slack/post")
        .into_iter()
        .filter(|p| p.get("blocks").is_some())
        .collect();
    assert_eq!(posts.len(), 2);
    assert_eq!(posts[0]["username"], "Deploy Bot");
    assert!(posts[1].get("username").is_none());
    assert_eq!(
        posts[1]["text"],
        "Deploy Bot: Approval needed: Run the migration"
    );
    assert!(!rt.agent.customize_ok(DEFAULT_CONNECTION_ID));
    h.host.shutdown().await;
}

/// The stream's record says what is about to be sent before each send and what Slack confirmed
/// after it, and is on disk before chat.stopStream goes out. A stop whose outcome is unknown
/// still covers the confirmed answer (not posted again); a last part Slack refused is posted by
/// the outbox, and only that part.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_stream_record_tracks_confirmed_text_and_precedes_the_stop() {
    let (h, rt, lease_seq) = connected(held()).await;
    let store = rt.conversations().clone();
    let watched: Arc<Mutex<Option<String>>> = Arc::default();
    let recorded_before_stop: Arc<Mutex<Vec<bool>>> = Arc::default();
    let saved_before_append: Arc<Mutex<Vec<bool>>> = Arc::default();
    let refuse_appends = Arc::new(std::sync::atomic::AtomicBool::new(false));
    {
        let store = store.clone();
        let (watched, seen, saved, refuse) = (
            watched.clone(),
            recorded_before_stop.clone(),
            saved_before_append.clone(),
            refuse_appends.clone(),
        );
        answer_with(&h, move |method, params| {
            let thread = watched.lock().unwrap().clone().unwrap_or_default();
            let records = store.streamed(&thread).unwrap();
            match method {
                "slack/stream_start" => Some(Ok(
                    json!({ "channelId": CHANNEL, "ts": "1700001400.000100" }),
                )),
                "slack/stream_append" => {
                    // The text about to go out is on disk, not yet counted as shown.
                    let part = params["markdownText"].as_str().unwrap_or_default();
                    saved.lock().unwrap().push(records.last().is_some_and(|r| {
                        r.text.ends_with(part) && r.shown_len + part.len() == r.text.len()
                    }));
                    Some(if refuse.load(std::sync::atomic::Ordering::SeqCst) {
                        Err(slack_refusal("message_not_found"))
                    } else {
                        Ok(json!({ "ok": true }))
                    })
                }
                "slack/stream_stop" => {
                    seen.lock().unwrap().push(!records.is_empty());
                    // The helper timed out holding the stop: its outcome is unknown.
                    Some(Err(SlackTransportError::Timeout(Duration::from_secs(20))))
                }
                _ => None,
            }
        });
    }

    let first = ask_bot(&h, &rt, lease_seq, "EvStop1x", "1700001410.000100").await;
    *watched.lock().unwrap() = Some(first.as_str().to_owned());
    let full = "Checked. Unknown stop.";
    let seq = stream_answer(&h, &first, "item-unknown", "Checked. ", "Unknown stop.").await;
    wait_for(|| scanned_past(&rt, &first, seq).then_some(())).await;
    flush_once(&rt, DEFAULT_CONNECTION_ID, lease_seq).await;
    assert_eq!(
        posts_of(&h, full),
        0,
        "a confirmed answer is not posted again"
    );
    let tail = h
        .calls("slack/stream_append")
        .pop()
        .expect("the tail was appended");
    assert_eq!(tail["markdownText"], "Unknown stop.");

    refuse_appends.store(true, std::sync::atomic::Ordering::SeqCst);
    let second = ask_bot(&h, &rt, lease_seq, "EvStop2x", "1700001420.000100").await;
    *watched.lock().unwrap() = Some(second.as_str().to_owned());
    stream_answer(&h, &second, "item-refused", "Checked. ", "Refused tail.").await;
    wait_for(|| (posts_of(&h, "Refused tail.") == 1).then_some(())).await;
    assert_eq!(
        posts_of(&h, "Checked. Refused tail."),
        0,
        "the confirmed head is not repeated"
    );

    assert_eq!(*recorded_before_stop.lock().unwrap(), [true, true]);
    let saved = saved_before_append.lock().unwrap().clone();
    assert!(!saved.is_empty() && saved.iter().all(|s| *s), "{saved:?}");
    assert!(store.streamed(first.as_str()).unwrap().is_empty());
    assert!(store.streamed(second.as_str()).unwrap().is_empty());
    h.host.shutdown().await;
}

/// Streams one answer (its head opens the stream, its tail comes right before the item ends)
/// and returns the seq of the result line that repeats it.
async fn stream_answer(h: &Harness, thread: &ThreadId, item: &str, head: &str, tail: &str) -> u64 {
    let item = ItemId::new(item);
    let full = format!("{head}{tail}");
    let (starts, stops) = (
        h.calls("slack/stream_start").len(),
        h.calls("slack/stream_stop").len(),
    );
    say(h, thread, &item, head).await;
    wait_for(|| (h.calls("slack/stream_start").len() > starts).then_some(())).await;
    say(h, thread, &item, tail).await;
    complete(h, thread, &item, &full).await;
    wait_for(|| (h.calls("slack/stream_stop").len() > stops).then_some(())).await;
    wait_for(|| {
        lines(h, thread).into_iter().find_map(|l| match l.event {
            LogEvent::UserNotified(ref n) if n.text == full => Some(l.seq),
            _ => None,
        })
    })
    .await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn workspace_unlinked_user_cannot_stop_full_access_session() {
    let h = harness_with(held()).await;
    handle_command(
        &h.host,
        SlackChannelOp::Configure {
            tool_opt_ins: None,
            connection_id: None,
            enabled: true,
            auth_mode: SlackAuthMode::Workspace,
            unlinked_runtime_mode_ceiling: goat2_contracts::RuntimeMode::ApprovalRequired,
            channel_scope: SlackChannelScope::All,
            allowed_channel_ids: Vec::new(),
            bot_bindings: Vec::new(),
            credentials: Some(SlackCredentialsInput {
                user_token: None,
                clear_user_token: false,
                app_token: Some(APP_TOKEN.into()),
                bot_token: Some(BOT_TOKEN.into()),
                signing_secret: None,
                clear_credentials: false,
            }),
        },
    )
    .await
    .unwrap();
    let rt = runtime(&h.host).unwrap();
    let lease_seq = rt.running_lease(DEFAULT_CONNECTION_ID).unwrap();
    rt.manager()
        .auth()
        .link_user_with_ceiling(
            DEFAULT_CONNECTION_ID,
            "T0123",
            "U0ALICE",
            "owner",
            goat2_contracts::RuntimeMode::FullAccess,
            1,
        )
        .unwrap();

    let root = "1700001500.000100";
    let thread = ask_bot(&h, &rt, lease_seq, "EvWsStop1", root).await;
    turn_of(&h, &thread).await;
    // Elevate the conversation thread to FullAccess (e.g. from desktop GOAT UI).
    h.host
        .append(
            &thread,
            vec![LogEvent::ThreadChanged(Box::new(
                goat2_contracts::ThreadChanged {
                    runtime_mode: Some(goat2_contracts::RuntimeMode::FullAccess),
                    ..Default::default()
                },
            ))],
        )
        .unwrap();
    let active = |h: &Harness| {
        h.host
            .inner
            .store
            .card(&thread)
            .and_then(|c| c.active_run_id)
    };
    wait_for(|| active(&h)).await;
    assert_eq!(
        h.host
            .inner
            .store
            .card(&thread)
            .unwrap()
            .engine
            .runtime_mode,
        goat2_contracts::RuntimeMode::FullAccess
    );

    // Unlinked Workspace user (capped at approval-required) tries to Stop Alice's full-access run.
    h.emit(stop_event(lease_seq, root, "U0UNLINKED"));
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert!(
        active(&h).is_some(),
        "unlinked workspace user must not interrupt a full-access session"
    );
    assert!(h.engine.active_turn(&thread).is_some());

    // Linked owner with full-access ceiling CAN stop it.
    h.emit(stop_event(lease_seq, root, "U0ALICE"));
    wait_for(|| active(&h).is_none().then_some(())).await;
    h.host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unlinked_user_notices_are_rate_limited_and_do_not_flood_outbox() {
    let (h, rt, lease_seq) = connected(FakeScript::default()).await;
    // Pause flush by pointing outbox check directly after inbound acks; we check durable outbox count.
    for idx in 0..5 {
        let ev = format!("EvSpam-{idx}");
        let ts = format!("170000160{idx}.000100");
        let handoff = format!("h-spam-{idx}");
        h.emit(SlackBridgeEvent::Inbound {
            connection_id: DEFAULT_CONNECTION_ID.into(),
            handoff_id: handoff.clone(),
            envelope: mention(&ev, &ts, "U0SPAMMER", lease_seq),
        });
        let ans = wait_for(|| {
            h.calls("slack/inbound_result")
                .into_iter()
                .find(|p| p["handoffId"] == handoff.as_str())
        })
        .await;
        assert_eq!(ans["ok"], true, "{ans}");
    }
    let rows = rt
        .manager()
        .outbox()
        .list_by_connection(DEFAULT_CONNECTION_ID)
        .unwrap();
    assert_eq!(
        rows.len(),
        1,
        "repeated unlinked-user messages within cooldown must enqueue at most one notice: {rows:?}"
    );
    h.host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn existing_conversation_does_not_route_messages_to_archived_bot() {
    let h = harness_with(FakeScript::default()).await;
    let bot_id = goat2_contracts::BotId::new("bot_slack_arch_test");
    crate::bot::registry::create_bot_with_id(
        &h.host,
        bot_id.clone(),
        "Archive Me".into(),
        "Test archived routing".into(),
        goat2_contracts::BotFace {
            shape: "squircle".into(),
            color: "zinc".into(),
            goat: false,
        },
        crate::bot::registry::initial_main_bot_selection(&h.host),
        goat2_contracts::BotRole::Member,
        None,
    )
    .unwrap();

    handle_command(
        &h.host,
        SlackChannelOp::Configure {
            tool_opt_ins: None,
            connection_id: None,
            enabled: true,
            auth_mode: SlackAuthMode::Linked,
            unlinked_runtime_mode_ceiling: goat2_contracts::RuntimeMode::ApprovalRequired,
            channel_scope: SlackChannelScope::All,
            allowed_channel_ids: Vec::new(),
            bot_bindings: vec![goat2_contracts::SlackBotBinding {
                channel_id: CHANNEL.into(),
                bot_id: bot_id.clone(),
            }],
            credentials: Some(SlackCredentialsInput {
                user_token: None,
                clear_user_token: false,
                app_token: Some(APP_TOKEN.into()),
                bot_token: Some(BOT_TOKEN.into()),
                signing_secret: None,
                clear_credentials: false,
            }),
        },
    )
    .await
    .unwrap();
    let rt = runtime(&h.host).unwrap();
    let lease_seq = rt.running_lease(DEFAULT_CONNECTION_ID).unwrap();
    rt.manager()
        .auth()
        .link_user(DEFAULT_CONNECTION_ID, "T0123", "U0ALICE", "owner", 1)
        .unwrap();

    let root = "1700001700.000100";
    let thread = ask_bot(&h, &rt, lease_seq, "EvArch1", root).await;
    let inputs_before = lines(&h, &thread)
        .into_iter()
        .filter(|l| matches!(l.event, LogEvent::InputAccepted(_)))
        .count();
    assert_eq!(inputs_before, 1);

    // Archive the bound bot.
    let archived = crate::bot::commands::archive_bot(&h.host, &bot_id).await;
    assert!(archived.is_ok(), "{archived:?}");

    // Send a follow-up in the exact same Slack thread.
    let handoff = "h-EvArch2";
    h.emit(SlackBridgeEvent::Inbound {
        connection_id: DEFAULT_CONNECTION_ID.into(),
        handoff_id: handoff.into(),
        envelope: json!({
            "connectionId": DEFAULT_CONNECTION_ID,
            "leaseSeq": lease_seq,
            "envelopeId": "env-EvArch2",
            "isDirectMessage": false,
            "surface": "mention",
            "text": "second message after archive",
            "replyAddress": { "channelId": CHANNEL, "teamId": "T0123", "threadTs": root },
            "dedup": {
                "eventId": "EvArch2",
                "messageTs": "1700001701.000200",
                "threadTs": root,
                "channelId": CHANNEL,
                "userId": "U0ALICE",
                "teamId": "T0123",
            },
        }),
    });
    let ans = wait_for(|| {
        h.calls("slack/inbound_result")
            .into_iter()
            .find(|p| p["handoffId"] == handoff)
    })
    .await;
    assert_eq!(ans["ok"], true, "{ans}");

    let inputs_after = lines(&h, &thread)
        .into_iter()
        .filter(|l| matches!(l.event, LogEvent::InputAccepted(_)))
        .count();
    assert_eq!(
        inputs_after, 1,
        "follow-up message must NOT be delivered into an archived bot's conversation thread"
    );
    let rows = rt
        .manager()
        .outbox()
        .list_by_connection(DEFAULT_CONNECTION_ID)
        .unwrap();
    assert!(
        rows.iter().any(|r| r.text.contains("not available")),
        "expected unavailable bot notice in outbox: {rows:?}"
    );
    h.host.shutdown().await;
}

#[test]
fn auth_notice_cooldown_is_bounded_and_expires_cleanly() {
    let state = super::super::agent::AgentState::default();
    let t0 = std::time::Instant::now();
    let window = Duration::from_secs(60);

    // Same user within cooldown is suppressed; expires after 60s.
    assert!(state.allow_auth_notice_at("c1", "U1", t0, window, 2));
    assert!(!state.allow_auth_notice_at("c1", "U1", t0 + Duration::from_secs(10), window, 2));
    assert!(state.allow_auth_notice_at("c1", "U2", t0 + Duration::from_secs(10), window, 2));

    // Bounded table saturated with active cooldowns fails closed (prevents OOM & eviction bypass).
    assert!(!state.allow_auth_notice_at("c1", "U3", t0 + Duration::from_secs(20), window, 2));
    // Existing user still suppressed.
    assert!(!state.allow_auth_notice_at("c1", "U1", t0 + Duration::from_secs(30), window, 2));

    // Once U1's cooldown expires at t0+61s, U1 is pruned so U3 fits alongside still-active U2
    // (inserted at t0+10s); once U2 also expires at t0+71s, U1 fits again cleanly.
    assert!(state.allow_auth_notice_at("c1", "U3", t0 + Duration::from_secs(61), window, 2));
    assert!(!state.allow_auth_notice_at("c1", "U1", t0 + Duration::from_secs(61), window, 2));
    assert!(state.allow_auth_notice_at("c1", "U1", t0 + Duration::from_secs(71), window, 2));
}
