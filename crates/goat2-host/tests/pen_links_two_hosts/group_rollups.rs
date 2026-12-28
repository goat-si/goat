//! Group rollups over Pen 2 between two real hosts: exact counts beyond the cards the hub holds, pages and group reads
//! answered by the machine that owns the threads.

use super::*;
use goat2_host::pen_links::IdentityAlerts;
use std::collections::HashSet;

/// More than the hub keeps of one machine (`REMOTE_CARDS_CAP`).
const CHILDREN: usize = 1_600;

fn created(owner: Option<&str>) -> ThreadCreated {
    ThreadCreated {
        capability_ceiling: None,
        title: "child".into(),
        kind: ThreadKind::User,
        bot_id: None,
        parent: None,
        launched_by: None,
        side_chat_of: owner.map(ThreadId::from),
        forked_from: None,
        engine_ref: None,
        project_id: None,
        workspace: None,
        client_request_id: None,
        request_hash: None,
        follow_up_mode: FollowUpMode::Steer,
        engine: EngineConfig {
            additional_workspace_roots: None,
            interaction_mode: None,
            provider_instance_id: "codex".into(),
            model_selection: ModelSelection {
                instance_id: "codex".into(),
                model: "test-model".into(),
                options: None,
            },
            runtime_mode: RuntimeMode::FullAccess,
            cwd: "/tmp".into(),
        },
        bot_work_kind: None,
        google_workspace_connectors: None,
    }
}

fn news(text: &str) -> LogEvent {
    LogEvent::UserNotified(goat2_contracts::UserNotified {
        work: None,
        stall: None,
        webhook: None,
        run_id: None,
        kind: goat2_contracts::NotifyKind::Result,
        text: text.into(),
        source: None,
    })
}

fn from_remote(frame: &Value) -> bool {
    frame["type"] == "group_rollups" && frame["nodeId"] == REMOTE_DEVICE_ID
}

/// The owner opens nothing here: it only has to know who calls.
struct NoWayBack;

impl PeerTransport for NoWayBack {
    fn open(&self, _target: ServiceTarget) -> TransportFuture {
        Box::pin(async { Err(LinkError::Unreachable) })
    }
}

/// What two linked machines have and the shared fixture leaves out: a dialer on this host, and the owner's binding of
/// this host's device. The owner's thread stream refuses a caller it has not bound.
fn link_thread_streams(fx: &TwoHostFixture) {
    fx.local.set_peer_dialer(Arc::new(PenPeerDialer::new(
        fx.local.pen_links_slot().clone(),
    )));
    let bindings = Arc::new(Bindings::in_memory());
    bindings
        .check_and_bind(LOCAL_DEVICE_ID, LOCAL_PEN_NODE, "2026-12-24T00:00:00Z")
        .unwrap();
    let links = PenLinks::with_transport(
        Arc::new(NoWayBack),
        REMOTE_PEN_NODE.to_owned(),
        RemoteLinks::new(),
        bindings,
        Arc::new(IdentityAlerts::default()),
        None,
    );
    links.sync(&[
        member(LOCAL_PEN_NODE, "Local Mac", true),
        member(REMOTE_PEN_NODE, "Remote Box", true),
    ]);
    *fx._remote.pen_links_slot().lock().unwrap() = Some(links);
}

fn owner_row(frame: &Value) -> Option<&Value> {
    frame["rows"]
        .as_array()?
        .iter()
        .find(|r| r["ownerThreadId"] == "far")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_linked_machine_reports_exact_counts_and_answers_its_pages_and_group_reads() {
    let fx = setup_two_hosts_with(PenLinksConfig::default()).await;
    link_thread_streams(&fx);
    let store = fx._remote.store();
    tokio::task::spawn_blocking({
        let store = store.clone();
        move || {
            store.create(&"far".into(), created(None)).unwrap();
            for i in 0..CHILDREN {
                let id = ThreadId::from(format!("k{i:04}"));
                store.create(&id, created(Some("far"))).unwrap();
                store.append(&id, vec![news("done")]).unwrap();
            }
        }
    })
    .await
    .unwrap();

    let mut ws = connect_ui(&fx.local_ws_url).await;
    send_json(
        &mut ws,
        json!({"type":"subscribe_cards","subId":"z","after":null,"includeRemote":true,
            "projectPage":{"kind":"initial","zeroIdleChildren":true,"initialBudget":35}}),
    )
    .await;
    let mut idle_children = 0;
    let mut counted = Value::Null;
    recv_until(&mut ws, |f| {
        if f["type"] == "card_changed" && f["card"]["sideChatOf"] == "far" {
            idle_children += 1;
        }
        if from_remote(f)
            && let Some(row) = owner_row(f)
            && row["unread"] == CHILDREN
        {
            assert!(f["omittedCount"].is_null(), "counted by the owner: {f}");
            counted = f.clone();
            return true;
        }
        false
    })
    .await;
    assert_eq!(idle_children, 0);
    let row = owner_row(&counted).unwrap().clone();
    assert_eq!(row["total"], CHILDREN);

    // every thread is reachable, also those the hub does not hold
    let mut seen: HashSet<String> = HashSet::new();
    let mut before = Value::Null;
    for page in 0.. {
        let sub = format!("g{page}");
        send_json(
            &mut ws,
            json!({"type":"subscribe_cards","subId":sub,"after":null,"includeRemote":true,
                "projectPage":{"kind":"group","groupKey":row["groupKey"],"nodeId":REMOTE_DEVICE_ID,
                    "limit":100,"before":before}}),
        )
        .await;
        let end = recv_until(&mut ws, |f| {
            assert!(!(f["type"] == "error"), "{f}");
            if f["type"] == "card_changed" && f["subId"] == json!(sub) {
                assert_eq!(f["card"]["machine"]["nodeId"], REMOTE_DEVICE_ID);
                assert_eq!(f["card"]["unread"], true);
                seen.insert(f["card"]["id"].as_str().unwrap().to_owned());
            }
            f["type"] == "card_page" && f["subId"] == json!(sub)
        })
        .await;
        assert_eq!(end["pages"][0]["totalCount"], CHILDREN);
        assert_eq!(end["pages"][0]["nodeId"], REMOTE_DEVICE_ID);
        before = end["pages"][0]["before"].clone();
        if before.is_null() {
            break;
        }
    }
    assert_eq!(seen.len(), CHILDREN);

    // news after the row the person saw stays unread on the owner
    store.append(&"k0000".into(), vec![news("later")]).unwrap();
    let mark = json!({"type":"mark_group_read","reqId":"m","clientRequestId":"k","groupKey":row["groupKey"],
        "untilSeq":row["latestSeq"],"epoch":counted["epoch"],
        "machine":{"nodeId":REMOTE_DEVICE_ID,"name":"Remote Box"}});
    send_json(&mut ws, mark.clone()).await;
    // The answer, the owner's new row, and the news that a card the hub does not hold, paged in above, was read. They
    // come in any order, so one wait takes all three.
    let (mut answer, mut row_changed, mut card_read) = (Value::Null, false, false);
    recv_until(&mut ws, |f| {
        if f["type"] == "command_result" {
            answer = f.clone();
        }
        if from_remote(f) && owner_row(f).is_some_and(|row| row["unread"] == 1) {
            row_changed = true;
        }
        // a read card leaves `unread` out
        if f["type"] == "card_changed"
            && f["card"]["id"] == "k0001"
            && f["card"]["unread"].is_null()
        {
            card_read = true;
        }
        !answer.is_null() && row_changed && card_read
    })
    .await;
    assert_eq!(answer["ok"], true, "{answer}");
    assert_eq!(answer["value"]["groupRead"]["marked"], CHILDREN - 1);
    assert_eq!(answer["value"]["groupRead"]["unread"], 1);
    let rollups = store.rollups().unwrap();
    assert_eq!(
        rollups.unread_of(&["k0000".into(), "k0001".into()]),
        [true, false]
    );

    // offline: refused, and nothing is retried
    fx.remote_online.store(false, Ordering::SeqCst);
    let mut offline = mark;
    offline["clientRequestId"] = json!("k2");
    send_json(&mut ws, offline).await;
    let answer = recv_until(&mut ws, |f| f["type"] == "command_result").await;
    assert_eq!(answer["ok"], false);
    assert_eq!(answer["error"]["reason"], "remote_unreachable", "{answer}");
}
