//! Outbound webhooks on the live host (B-07): the publish path, the board effect hub and host
//! shutdown, end to end. Deliveries go to a loopback receiver under the isolated test policy;
//! waits are bounded polls. (The subscription API is tested next to its router in
//! goat2-host-gateway.)

use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::{
    BoardEpoch, BoardEvent, BoardEventId, BoardEventKind, BoardPostResult, BoardPrincipal,
    BoardProvenance, LogEvent, RequestId, RequestKind, RequestOpened, RequestOrigin, RunFinished,
    RunId, RunOutcome, RunStarted,
};
use goat2_host_gateway::gateway::outbound_webhooks::test_support::Receiver;
use goat2_host_gateway::gateway::outbound_webhooks::{
    CreateSubscription, DispatcherConfig, EVENT_HEADER, NetGuard, OUTBOUND_WEBHOOKS_DB,
    OutboundWebhookDispatcher, OutboundWebhookStore, PayloadMode, SIGNATURE_HEADER,
    TIMESTAMP_HEADER, dispatcher::system_clock, verify_signature,
};
use goat2_host_ports::board::{BoardEffects, PostOutcome};
use serde_json::{Value, json};

use crate::api::WsHost as _;
use crate::core::test_hosts::{make_host_with, selection};
use crate::gateway::webhooks::WebhookSecret;

const SECRET: &str = "host-test-signing-secret-01";
const WAIT: Duration = Duration::from_secs(10);

fn store_in(dir: &std::path::Path) -> Arc<OutboundWebhookStore> {
    let secrets = crate::secrets::FileSecretStore::open(dir.join("owh-secrets")).unwrap();
    Arc::new(OutboundWebhookStore::open(dir.join(OUTBOUND_WEBHOOKS_DB), Arc::new(secrets)).unwrap())
}

fn approval(id: &str, summary: &str) -> RequestOpened {
    RequestOpened {
        response_mode: None,
        restart_questions: None,
        resumed_after_restart: None,
        computer_use_app: None,
        code_cell_approval: None,
        opened_at: None,
        request_id: RequestId::new(id),
        run_id: None,
        item_id: None,
        kind: RequestKind::Approval,
        summary: summary.into(),
        context: None,
        options: None,
        recommended: None,
        item: None,
        origin: Some(RequestOrigin::Agent),
        expires_at: None,
        secret: None,
        handoff: None,
    }
}

fn board_post(kind: BoardEventKind, replayed: bool) -> PostOutcome {
    PostOutcome {
        result: BoardPostResult {
            event: BoardEvent {
                channel: None,
                outcome_id: None,
                board_id: goat2_contracts::BoardId::new("brd_test"),
                epoch: BoardEpoch::new("epoch"),
                seq: 3,
                event_id: BoardEventId::new(if replayed { "bev_replayed" } else { "bev_new" }),
                author: BoardPrincipal::Person,
                kind,
                text: "deploy is blocked".into(),
                to: vec![],
                broadcast: false,
                reply_to: None,
                root_event_id: BoardEventId::new("bev_new"),
                hop: 0,
                membership_generation: 1,
                urgent: false,
                attachment_ids: vec![],
                provenance: BoardProvenance::Trusted,
                created_at: "2026-12-18T00:00:00Z".into(),
                client_request_id: None,
                system: None,
            },
            replayed,
            unwoken: vec![],
        },
        deliveries: vec![],
        woken: vec![],
        wake_owner: false,
    }
}

#[tokio::test]
async fn live_publish_path_and_board_hub_reach_the_subscriber() {
    let receiver = Receiver::start().await.unwrap();
    let (host, dir, _fake) = make_host_with(|_| {}, Default::default()).await;
    // Nothing installed yet: every feed is a no-op.
    assert!(host.outbound_webhooks().dispatcher().is_none());
    let open = |dir: &std::path::Path| {
        OutboundWebhookDispatcher::new(
            store_in(dir),
            NetGuard::isolated_test_loopback(),
            system_clock(),
            DispatcherConfig::default(),
        )
        .unwrap()
    };
    let (dispatcher, rx) = open(dir.path());
    let values = Arc::clone(host.approval_values());
    host.outbound_webhooks()
        .install(Arc::clone(&dispatcher), rx, Arc::clone(&values))
        .unwrap();
    // One per host.
    let (second, second_rx) = open(&dir.path().join("second"));
    assert!(
        host.outbound_webhooks()
            .install(second, second_rx, values)
            .is_err()
    );
    let hook = dispatcher
        .create_subscription(CreateSubscription {
            name: None,
            url: receiver.url("/hook"),
            events: vec![
                "run.completed".into(),
                "approval.requested".into(),
                "board.alert".into(),
            ],
            secret: Some(SECRET.into()),
            enabled: true,
            payload: Default::default(),
        })
        .unwrap()
        .subscription
        .id;
    // A second receiver asks for general thread events with the safe_generic payload only.
    dispatcher
        .create_subscription(CreateSubscription {
            name: None,
            url: receiver.url("/generic"),
            events: vec!["thread.needs_input".into(), "thread.completed".into()],
            secret: Some(SECRET.into()),
            enabled: true,
            payload: PayloadMode::SafeGeneric,
        })
        .unwrap();
    assert!(host.outbound_webhooks().bus().unwrap().is_active());

    let id = host
        .command(
            serde_json::from_value(json!({
                "type": "start_thread", "reqId": "create", "clientRequestId": "create",
                "kind": "user", "modelSelection": selection(), "cwd": dir.path()
            }))
            .unwrap(),
        )
        .await
        .unwrap()
        .thread_id
        .unwrap();
    host.append(
        &id,
        vec![LogEvent::RequestOpened(approval(
            "req_out",
            "deploy to prod",
        ))],
    )
    .unwrap();
    let run = RunId::new("run_out");
    host.append(
        &id,
        vec![
            LogEvent::RunStarted(RunStarted {
                run_id: run.clone(),
                generation: 1,
                input_ids: vec![],
                engine_ref: None,
            }),
            LogEvent::RunFinished(RunFinished {
                run_id: run.clone(),
                stopped_by: None,
                outcome: RunOutcome::Completed,
                reason: None,
                model_unavailable: None,
                token_usage: None,
            }),
        ],
    )
    .unwrap();
    // A replayed board post and a routine one send nothing; an escalation does.
    let hub = host.board().effects();
    hub.post_committed(
        &goat2_contracts::BoardId::new("brd_test"),
        &board_post(BoardEventKind::Blocked, true),
    );
    hub.post_committed(
        &goat2_contracts::BoardId::new("brd_test"),
        &board_post(BoardEventKind::Progress, false),
    );
    hub.post_committed(
        &goat2_contracts::BoardId::new("brd_test"),
        &board_post(BoardEventKind::Blocked, false),
    );

    let seen = receiver.wait_for(5, WAIT).await;
    let (generic, seen): (Vec<_>, Vec<_>) = seen.into_iter().partition(|r| r.path == "/generic");
    let mut generic_kinds: Vec<_> = generic
        .iter()
        .map(|r| r.header(EVENT_HEADER).unwrap_or_default().to_owned())
        .collect();
    generic_kinds.sort();
    assert_eq!(generic_kinds, ["thread.completed", "thread.needs_input"]);
    for req in &generic {
        let text = String::from_utf8(req.body.clone()).unwrap();
        assert!(!text.contains("deploy to prod"), "{text}");
        let body: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(body["payload"], "safe_generic");
        assert_eq!(body["data"]["threadId"], id.as_str());
        assert!(body["data"].get("title").is_none() && body["data"].get("summary").is_none());
    }
    let mut kinds: Vec<_> = seen
        .iter()
        .map(|r| r.header(EVENT_HEADER).unwrap_or_default().to_owned())
        .collect();
    kinds.sort();
    assert_eq!(
        kinds,
        ["approval.requested", "board.alert", "run.completed"]
    );
    let secret = WebhookSecret::new(SECRET).unwrap();
    for req in &seen {
        let ts: u64 = req.header(TIMESTAMP_HEADER).unwrap().parse().unwrap();
        assert!(verify_signature(
            &secret,
            ts,
            &req.body,
            req.header(SIGNATURE_HEADER).unwrap(),
            ts,
            0
        ));
        let body: Value = serde_json::from_slice(&req.body).unwrap();
        match body["type"].as_str().unwrap() {
            "run.completed" => {
                assert_eq!(body["data"]["threadId"], id.as_str());
                assert_eq!(body["data"]["runId"], "run_out");
            }
            "approval.requested" => {
                assert_eq!(body["data"]["requestId"], "req_out");
                assert_eq!(body["data"]["summary"], "deploy to prod");
            }
            "board.alert" => {
                assert_eq!(body["data"]["eventId"], "bev_new");
                assert_eq!(body["data"]["kind"], "blocked");
            }
            other => panic!("unexpected {other}"),
        }
    }
    // The replayed and the routine board post were never queued: three deliveries in all.
    assert_eq!(dispatcher.deliveries(&hook, 10).unwrap().len(), 3);
    // Host shutdown stops the worker: the bus turns publishers away afterwards.
    host.shutdown().await;
    assert!(!host.outbound_webhooks().bus().unwrap().is_active());
}
