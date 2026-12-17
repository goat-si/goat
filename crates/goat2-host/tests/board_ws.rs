//! Thread boards over a real UI WebSocket (capability board_ws/1): a subscription that never creates a
//! board, live updates from WebSocket and agent (MCP-side) commits, resume without duplicates, lost
//! cursors, the person's explicit join of a moved thread, and the paired-phone frame policy.

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use goat2_contracts::{
    BOARD_WS_CAPABILITY, BoardId, BoardPlanUpdateInput, BoardPostInput, BoardTrustPartition,
    ClientFrame, ThreadId,
};
use goat2_host::api::WsHost;
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::fake::{FakeEngine, FakeScript};
use goat2_host::stall::StallRecorder;
use goat2_host::store::LaneAStore;
use goat2_host::ws::phone::{PhoneFramePolicy, phone_frame_allowed_for_scopes, phone_frame_policy};
use goat2_host::ws::router;
use goat2_host_ports::board::{BoardCaller, BoardEffectiveWakePolicy, BoardService, BoardStore};
use serde_json::{Value, json};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

type Ws = WebSocketStream<MaybeTlsStream<TcpStream>>;

struct Harness {
    _dir: tempfile::TempDir,
    data: std::path::PathBuf,
    host: Host,
    url: String,
    server: tokio::task::JoinHandle<()>,
}

impl Drop for Harness {
    fn drop(&mut self) {
        self.server.abort();
    }
}

async fn harness() -> Harness {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().to_path_buf();
    let opts = HostOptions::new(data.clone(), 1, "ui-token".into(), "/tmp".into());
    let (store, _) = LaneAStore::open(&data).unwrap();
    let stall = StallRecorder::open(&data).unwrap();
    let host = Host::open(
        opts,
        Arc::new(store),
        Arc::new(FakeEngine::new(FakeScript::default())),
        stall,
    )
    .unwrap();
    host.start(&[]).await.unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/ws?token=ui-token", listener.local_addr().unwrap());
    let app = router(Arc::new(host.clone()));
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    Harness {
        _dir: dir,
        data,
        host,
        url,
        server,
    }
}

async fn connect(h: &Harness) -> Ws {
    tokio_tungstenite::connect_async(&h.url).await.unwrap().0
}

async fn thread(h: &Harness, id: &str) -> ThreadId {
    h.host
        .command(
            serde_json::from_value(json!({
                "type": "start_thread", "reqId": id, "clientRequestId": id, "kind": "user",
                "title": id, "modelSelection": {"instanceId": "codex", "model": "m"}
            }))
            .unwrap(),
        )
        .await
        .unwrap()
        .thread_id
        .unwrap()
}

fn board_dirs(data: &Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(data.join("threads")) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter(|entry| entry.path().join("board").exists())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect()
}

async fn send(ws: &mut Ws, frame: Value) {
    ws.send(Message::text(frame.to_string())).await.unwrap();
}

/// Frames until one matches; every frame read on the way is kept in `seen`.
async fn until(
    ws: &mut Ws,
    seen: &mut Vec<Value>,
    what: &str,
    matches: impl Fn(&Value) -> bool,
) -> Value {
    tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            let Some(Ok(message)) = ws.next().await else {
                panic!("the connection closed while waiting for {what}");
            };
            let Message::Text(text) = message else {
                continue;
            };
            let frame: Value = serde_json::from_str(&text).unwrap();
            seen.push(frame.clone());
            if matches(&frame) {
                return frame;
            }
        }
    })
    .await
    .unwrap_or_else(|_| panic!("timed out waiting for {what}; saw {seen:?}"))
}

async fn ask(ws: &mut Ws, seen: &mut Vec<Value>, frame: Value) -> Value {
    let req = frame["reqId"].as_str().unwrap().to_owned();
    send(ws, frame).await;
    until(ws, seen, &req, |f| {
        f["type"] == "command_result" && f["reqId"] == req.as_str()
    })
    .await
}

fn event_seqs(seen: &[Value], board: &BoardId) -> Vec<u64> {
    seen.iter()
        .filter(|f| {
            f["type"] == "board_update"
                && f["boardId"] == board.as_str()
                && f["update"]["type"] == "event"
        })
        .map(|f| f["update"]["event"]["seq"].as_u64().unwrap())
        .collect()
}

fn is_update(f: &Value, kind: &str) -> bool {
    f["type"] == "board_update" && f["update"]["type"] == kind
}

async fn create_board(h: &Harness, owner: &ThreadId) {
    h.host
        .board()
        .create_board(
            owner.clone(),
            BoardTrustPartition::Personal,
            BoardEffectiveWakePolicy::Always,
        )
        .await
        .unwrap();
}

fn post_input(board: &BoardId, text: &str, key: &str) -> BoardPostInput {
    serde_json::from_value(json!({
        "boardId": board, "kind": "progress", "text": text, "clientRequestId": key
    }))
    .unwrap()
}

/// An agent's post through the board service, as the MCP router makes it.
async fn agent_post(h: &Harness, owner: &ThreadId, board: &BoardId, text: &str, key: &str) -> u64 {
    h.host
        .board()
        .service()
        .post(
            &BoardCaller::personal_thread(owner.clone()),
            post_input(board, text, key),
        )
        .await
        .unwrap()
        .event
        .seq
}

#[tokio::test]
async fn host_status_advertises_board_ws() {
    let h = harness().await;
    let mut ws = connect(&h).await;
    let mut seen = Vec::new();
    send(
        &mut ws,
        json!({"type": "subscribe_host_status", "subId": "hs"}),
    )
    .await;
    let status = until(&mut ws, &mut seen, "host_status", |f| {
        f["type"] == "host_status"
    })
    .await;
    assert_eq!(status["boardWs"], true, "{status}");
    assert_eq!(status["boardWsV2"], true, "{status}");
    assert_eq!(BOARD_WS_CAPABILITY, "board_ws/1");
}

#[tokio::test]
async fn a_missing_board_is_watched_without_being_created_then_goes_live() {
    let h = harness().await;
    let owner = thread(&h, "owner").await;
    let board = BoardId::for_owner(&owner);
    let mut ws = connect(&h).await;
    let mut seen = Vec::new();

    let answer = ask(
        &mut ws,
        &mut seen,
        json!({"type": "subscribe_board", "reqId": "sub", "boardId": board}),
    )
    .await;
    assert_eq!(answer["ok"], true, "{answer}");
    let subscription = &answer["value"]["boardSubscription"];
    assert!(subscription.get("summary").is_none(), "{answer}");
    assert_eq!(subscription["afterSeq"], 0);
    let summary = ask(
        &mut ws,
        &mut seen,
        json!({"type": "board_action", "reqId": "sum", "clientRequestId": "sum",
               "action": {"action": "summary", "boardId": board}}),
    )
    .await;
    assert_eq!(summary["ok"], true, "{summary}");
    assert!(
        summary["value"]["boardAction"].get("summary").is_none(),
        "{summary}"
    );
    assert!(
        board_dirs(&h.data).is_empty(),
        "subscribing and reading created no board"
    );

    // The owner creates its board and an agent posts: both arrive live, in order, once.
    create_board(&h, &owner).await;
    let agent_seq = agent_post(&h, &owner, &board, "from the agent", "a1").await;
    until(&mut ws, &mut seen, "the agent's post", |f| {
        is_update(f, "event") && f["update"]["event"]["seq"] == agent_seq
    })
    .await;
    assert_eq!(
        event_seqs(&seen, &board),
        (1..=agent_seq).collect::<Vec<_>>()
    );

    // The person posts over the socket.
    let posted = ask(
        &mut ws,
        &mut seen,
        json!({"type": "board_action", "reqId": "p1", "clientRequestId": "p1",
               "action": {"action": "post", "input": {"boardId": board, "kind": "instruction",
                          "text": "from the person", "clientRequestId": "person-1"}}}),
    )
    .await;
    assert_eq!(posted["ok"], true, "{posted}");
    let result = &posted["value"]["boardAction"];
    assert_eq!(result["action"], "post");
    assert_eq!(result["result"]["event"]["author"]["kind"], "person");
    let person_seq = result["result"]["event"]["seq"].as_u64().unwrap();
    until(&mut ws, &mut seen, "the person's post", |f| {
        is_update(f, "event") && f["update"]["event"]["seq"] == person_seq
    })
    .await;

    // A plan edit over the socket arrives as a plan update.
    let plan = ask(
        &mut ws,
        &mut seen,
        json!({"type": "board_action", "reqId": "plan", "clientRequestId": "plan",
               "action": {"action": "plan_update", "input": {"boardId": board, "expectedRevision": 0,
                          "goal": {"title": "Ship", "line": "Merged and green"}, "outcomes": []}}}),
    )
    .await;
    assert_eq!(plan["ok"], true, "{plan}");
    until(&mut ws, &mut seen, "the plan update", |f| {
        is_update(f, "plan") && f["update"]["plan"]["revision"] == 1
    })
    .await;

    // The owner's plan edit through the service (the MCP path announces nothing) arrives by the tick.
    let input: BoardPlanUpdateInput = serde_json::from_value(json!({
        "boardId": board, "expectedRevision": 1, "outcomes": [{"id": "o1", "text": "Tests pass"}]
    }))
    .unwrap();
    h.host
        .board()
        .service()
        .plan_update(&BoardCaller::personal_thread(owner.clone()), input)
        .await
        .unwrap();
    until(&mut ws, &mut seen, "the agent's plan update", |f| {
        is_update(f, "plan") && f["update"]["plan"]["revision"] == 2
    })
    .await;

    // A tombstone ends writes and shows in the summary.
    h.host
        .board()
        .service()
        .tombstone(&BoardCaller::Person, &board)
        .await
        .unwrap();
    until(&mut ws, &mut seen, "the tombstoned summary", |f| {
        is_update(f, "summary") && f["update"]["summary"]["tombstoned"] == true
    })
    .await;
    let seqs = event_seqs(&seen, &board);
    let mut sorted = seqs.clone();
    sorted.dedup();
    assert_eq!(seqs, sorted, "events arrive in order, each once: {seqs:?}");

    // Unsubscribed, nothing more arrives for the board.
    let gone = ask(
        &mut ws,
        &mut seen,
        json!({"type": "unsubscribe_board", "reqId": "unsub", "boardId": board}),
    )
    .await;
    assert_eq!(gone["ok"], true, "{gone}");
    assert_eq!(board_dirs(&h.data), vec![owner.as_str().to_owned()]);
}

#[tokio::test]
async fn a_reconnect_resumes_after_its_cursor_and_lost_cursors_are_refused() {
    let h = harness().await;
    let owner = thread(&h, "owner").await;
    let board = BoardId::for_owner(&owner);
    create_board(&h, &owner).await;
    let mut last = 0;
    for n in 0..6 {
        last = agent_post(&h, &owner, &board, &format!("post {n}"), &format!("k{n}")).await;
    }
    let mut ws = connect(&h).await;
    let mut seen = Vec::new();
    let first = ask(
        &mut ws,
        &mut seen,
        json!({"type": "subscribe_board", "reqId": "s1", "boardId": board}),
    )
    .await;
    let summary = &first["value"]["boardSubscription"]["summary"];
    let epoch = summary["epoch"].as_str().unwrap().to_owned();
    assert_eq!(summary["highWater"], last);
    assert_eq!(first["value"]["boardSubscription"]["afterSeq"], last);
    drop(ws);

    // A new connection resumes after seq 3: it gets 4.. exactly once, then the live post.
    let mut ws = connect(&h).await;
    let mut seen = Vec::new();
    let resumed = ask(
        &mut ws,
        &mut seen,
        json!({"type": "subscribe_board", "reqId": "s2", "boardId": board, "afterSeq": 3, "epoch": epoch}),
    )
    .await;
    assert_eq!(resumed["ok"], true, "{resumed}");
    let live = agent_post(&h, &owner, &board, "live", "live").await;
    until(&mut ws, &mut seen, "the live post", |f| {
        is_update(f, "event") && f["update"]["event"]["seq"] == live
    })
    .await;
    assert_eq!(event_seqs(&seen, &board), (4..=live).collect::<Vec<_>>());

    // Another epoch and a cursor past the board's history are refused with the board's body.
    let wrong = ask(
        &mut ws,
        &mut seen,
        json!({"type": "subscribe_board", "reqId": "s3", "boardId": board, "afterSeq": 2,
               "epoch": "00000000-0000-0000-0000-000000000000"}),
    )
    .await;
    assert_eq!(wrong["ok"], false, "{wrong}");
    assert_eq!(wrong["error"]["reason"], "epoch_mismatch", "{wrong}");
    assert_eq!(wrong["error"]["details"]["code"], "epoch_mismatch");

    let store = h.host.board().store().clone();
    let id = board.clone();
    tokio::task::spawn_blocking(move || store.compact(&id, 2))
        .await
        .unwrap()
        .unwrap();
    let expired = ask(
        &mut ws,
        &mut seen,
        json!({"type": "subscribe_board", "reqId": "s4", "boardId": board, "afterSeq": 1, "epoch": epoch}),
    )
    .await;
    assert_eq!(expired["ok"], false, "{expired}");
    assert_eq!(expired["error"]["reason"], "cursor_expired", "{expired}");
    assert!(
        expired["error"]["details"]["retainedFromSeq"]
            .as_u64()
            .unwrap()
            > 2,
        "{expired}"
    );
}

#[tokio::test]
async fn the_person_enrols_a_moved_thread_from_the_next_sequence_only() {
    let h = harness().await;
    let owner = thread(&h, "owner").await;
    let worker = thread(&h, "worker").await;
    let board = BoardId::for_owner(&owner);
    let mut ws = connect(&h).await;
    let mut seen = Vec::new();

    // Moving the worker under the owner enrols nothing and creates no board.
    let moved = ask(
        &mut ws,
        &mut seen,
        json!({"type": "set_thread_parent", "reqId": "mv", "clientRequestId": "mv",
               "threadId": worker, "parentThreadId": owner}),
    )
    .await;
    assert_eq!(moved["ok"], true, "{moved}");
    assert!(board_dirs(&h.data).is_empty(), "a move creates no board");

    // History before the join stays hidden from the worker.
    create_board(&h, &owner).await;
    agent_post(&h, &owner, &board, "before the join", "b1").await;
    let high_water = agent_post(&h, &owner, &board, "still before", "b2").await;
    let joined = ask(
        &mut ws,
        &mut seen,
        json!({"type": "board_action", "reqId": "join", "clientRequestId": "join",
               "action": {"action": "join_thread", "boardId": board, "alias":"shipper", "threadId": worker}}),
    )
    .await;
    assert_eq!(joined["ok"], true, "{joined}");
    let membership = &joined["value"]["boardAction"]["result"]["membership"];
    assert_eq!(membership["origin"], "explicit_join");
    assert_eq!(membership["alias"], "shipper");
    let listed = ask(&mut ws,&mut seen,json!({"type":"board_action","reqId":"members","clientRequestId":"members","action":{"action":"members","input":{"boardId":board}}})).await;
    let roster = &listed["value"]["boardAction"]["result"]["roster"];
    let row = roster
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["alias"] == "shipper")
        .unwrap();
    assert_eq!(row["status"], "waiting");
    assert!(row["hostName"].is_string());
    assert_eq!(membership["threadKey"], worker.as_str());
    assert_eq!(membership["joinedAtSeq"], high_water + 1);
    agent_post(&h, &owner, &board, "after the join", "a1").await;
    let read = h
        .host
        .board()
        .service()
        .read(
            &BoardCaller::personal_thread(worker.clone()),
            serde_json::from_value(json!({"boardId": board})).unwrap(),
        )
        .await
        .unwrap();
    assert!(!read.events.is_empty());
    assert!(
        read.events.iter().all(|event| event.seq > high_water),
        "the worker sees nothing from before its join: {:?}",
        read.events.iter().map(|e| e.seq).collect::<Vec<_>>()
    );
    assert!(
        read.events
            .iter()
            .any(|event| event.text == "after the join")
    );

    // The worker's boards list the one it joined.
    let listed = ask(
        &mut ws,
        &mut seen,
        json!({"type": "board_action", "reqId": "list", "clientRequestId": "list",
               "action": {"action": "list_for_thread", "threadId": worker}}),
    )
    .await;
    let boards = &listed["value"]["boardAction"]["result"]["boards"];
    assert_eq!(boards.as_array().map(Vec::len), Some(1), "{listed}");
    assert_eq!(boards[0]["summary"]["boardId"], board.as_str());

    // A board the owner never made is created by the join; an unknown thread is refused.
    let second = thread(&h, "second").await;
    let second_board = BoardId::for_owner(&second);
    let lazy = ask(
        &mut ws,
        &mut seen,
        json!({"type": "board_action", "reqId": "lazy", "clientRequestId": "lazy",
               "action": {"action": "join_thread", "boardId": second_board, "threadId": worker}}),
    )
    .await;
    assert_eq!(lazy["ok"], true, "{lazy}");
    assert!(board_dirs(&h.data).contains(&second.as_str().to_owned()));
    let unknown = ask(
        &mut ws,
        &mut seen,
        json!({"type": "board_action", "reqId": "nope", "clientRequestId": "nope",
               "action": {"action": "join_thread", "boardId": board, "threadId": "thr_missing"}}),
    )
    .await;
    assert_eq!(unknown["ok"], false, "{unknown}");
    assert_eq!(unknown["error"]["reason"], "not_found");
    // The person is not a thread: a plain join is refused.
    let plain = ask(
        &mut ws,
        &mut seen,
        json!({"type": "board_action", "reqId": "plain", "clientRequestId": "plain",
               "action": {"action": "join", "input": {"boardId": board}}}),
    )
    .await;
    assert_eq!(plain["error"]["reason"], "forbidden", "{plain}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn membership_boundary_join_checks_both_threads_lineage_before_creating_board() {
    use goat2_contracts::{
        DISCORD_CONVERSATION_THREAD_PREFIX, ItemId, LogEvent, ParentRef, ThreadKind,
    };

    let h = harness().await;
    let personal = thread(&h, "personal").await;
    let channel = ThreadId::new(format!("{DISCORD_CONVERSATION_THREAD_PREFIX}channel"));
    let worker = ThreadId::new("thr_channel_child");
    let store = h.host.store();
    let LogEvent::ThreadCreated(created) = store.read_after(&personal, 0).unwrap()[0].event.clone()
    else {
        panic!("missing thread creation");
    };
    let mut created = *created;
    created.client_request_id = None;
    created.request_hash = None;
    store.create(&channel, created.clone()).unwrap();
    created.kind = ThreadKind::Worker;
    created.parent = Some(ParentRef {
        thread_id: channel.clone(),
        by_item_id: ItemId::from("item"),
        wake_policy: Default::default(),
    });
    store.create(&worker, created).unwrap();
    let mut ws = connect(&h).await;
    let mut seen = Vec::new();
    for (req, owner, member) in [
        ("member", &personal, &worker),
        ("owner", &worker, &personal),
        ("external", &worker, &channel),
    ] {
        let answer = ask(
            &mut ws,
            &mut seen,
            json!({"type": "board_action", "reqId": req, "clientRequestId": req,
                   "action": {"action": "join_thread", "boardId": BoardId::for_owner(owner),
                              "threadId": member}}),
        )
        .await;
        if member == &channel {
            assert_eq!(answer["ok"], true, "{answer}");
            assert_eq!(
                answer["value"]["boardAction"]["result"]["membership"]["trustPartition"],
                "external"
            );
        } else {
            assert_eq!(answer["error"]["reason"], "forbidden", "{answer}");
            assert!(board_dirs(&h.data).is_empty());
        }
    }

    // A board created with a stale personal partition must not admit the external worker.
    create_board(&h, &channel).await;
    let stale = ask(
        &mut ws,
        &mut seen,
        json!({"type": "board_action", "reqId": "stale", "clientRequestId": "stale",
               "action": {"action": "join_thread", "boardId": BoardId::for_owner(&channel),
                          "threadId": worker}}),
    )
    .await;
    assert_eq!(stale["error"]["reason"], "forbidden", "{stale}");
}

#[test]
fn paired_phones_read_and_act_on_boards_by_scope() {
    let frame = |value: Value| -> ClientFrame { serde_json::from_value(value).unwrap() };
    let subscribe = frame(json!({"type": "subscribe_board", "reqId": "s", "boardId": "brd_thr_a"}));
    let unsubscribe =
        frame(json!({"type": "unsubscribe_board", "reqId": "u", "boardId": "brd_thr_a"}));
    let read = frame(
        json!({"type": "board_action", "reqId": "r", "clientRequestId": "r",
        "action": {"action": "read", "input": {"boardId": "brd_thr_a"}}}),
    );
    let post = frame(
        json!({"type": "board_action", "reqId": "p", "clientRequestId": "p",
        "action": {"action": "post", "input": {"boardId": "brd_thr_a", "kind": "progress",
                   "text": "hi", "clientRequestId": "k"}}}),
    );
    let join = frame(
        json!({"type": "board_action", "reqId": "j", "clientRequestId": "j",
        "action": {"action": "join_thread", "boardId": "brd_thr_a", "threadId": "thr_b"}}),
    );
    let resolve = frame(
        json!({"type": "board_action", "reqId": "a", "clientRequestId": "a",
        "action": {"action": "ack", "input": {"boardId": "brd_thr_a", "eventId": "bev_1", "state": "resolved"}}}),
    );
    assert_eq!(
        phone_frame_policy(&resolve),
        PhoneFramePolicy::Scope("orchestration:operate")
    );
    assert_eq!(
        phone_frame_policy(&subscribe),
        PhoneFramePolicy::Scope("orchestration:read")
    );
    assert_eq!(
        phone_frame_policy(&unsubscribe),
        PhoneFramePolicy::SessionControl
    );
    assert_eq!(
        phone_frame_policy(&read),
        PhoneFramePolicy::Scope("orchestration:read")
    );
    assert_eq!(
        phone_frame_policy(&post),
        PhoneFramePolicy::Scope("orchestration:operate")
    );
    assert_eq!(
        phone_frame_policy(&join),
        PhoneFramePolicy::Scope("orchestration:operate")
    );
    let owner = goat2_contracts::AUTH_STANDARD_CLIENT_SCOPES;
    for frame in [&subscribe, &unsubscribe, &read, &post, &join] {
        assert!(phone_frame_allowed_for_scopes(frame, owner), "{frame:?}");
    }
    let reader = ["orchestration:read"];
    for op in ["list", "archive", "create", "subscribe", "unsubscribe"] {
        let channel = frame(
            json!({"type":"board_action","reqId":"ch","clientRequestId":"ch","action":{"action":"channel","input":{"boardId":"brd_thr_a","op":op,"channel":"release"}}}),
        );
        assert_eq!(
            phone_frame_allowed_for_scopes(&channel, &reader),
            op == "list"
        );
    }
    assert!(phone_frame_allowed_for_scopes(&subscribe, &reader));
    assert!(phone_frame_allowed_for_scopes(&read, &reader));
    assert!(!phone_frame_allowed_for_scopes(&post, &reader));
    assert!(!phone_frame_allowed_for_scopes(&join, &reader));
    assert!(!phone_frame_allowed_for_scopes(&resolve, &reader));
    // Desktop-only frames stay desktop-only.
    let fleet_pivot = frame(
        json!({"type": "fleet_update_check", "reqId": "f", "clientRequestId": "f",
        "hosts": ["peer-1"]}),
    );
    assert_eq!(
        phone_frame_policy(&fleet_pivot),
        PhoneFramePolicy::LocalUiOnly
    );
}

#[tokio::test]
async fn channels_precede_events_only_on_v2_watches() {
    let h = harness().await;
    let owner = thread(&h, "owner").await;
    let board = BoardId::for_owner(&owner);
    create_board(&h, &owner).await;
    let mut ws = connect(&h).await;
    let mut seen = Vec::new();
    let reply = ask(&mut ws, &mut seen, json!({"type":"board_action","reqId":"ch","clientRequestId":"ch","action":{"action":"channel","input":{"boardId":board,"op":"create","channel":"release"}}})).await;
    assert_eq!(reply["ok"], true, "{reply}");
    let plan = ask(
        &mut ws,
        &mut seen,
        json!({
            "type": "board_action",
            "reqId": "plan",
            "clientRequestId": "plan",
            "action": {
                "action": "plan_update",
                "input": {
                    "boardId": board,
                    "expectedRevision": 0,
                    "outcomes": [{"id": "o1", "text": "ship", "channel": "release", "members": ["@owner"]}]
                }
            }
        }),
    )
    .await;
    assert_eq!(plan["ok"], true, "{plan}");
    let epoch = h
        .host
        .board()
        .store()
        .summary(&board)
        .unwrap()
        .unwrap()
        .epoch;
    let seq = agent_post(&h, &owner, &board, "ready", "p1").await;
    for v2 in [false, true] {
        let mut ws = connect(&h).await;
        let mut seen = Vec::new();
        let sub = ask(&mut ws,&mut seen,json!({"type":"subscribe_board","reqId":"sub","boardId":board,"afterSeq":0,"epoch":epoch,"v2":v2})).await;
        assert_eq!(sub["ok"], true, "{sub}");
        until(&mut ws, &mut seen, "catch up", |f| {
            is_update(f, "summary") && f["update"]["summary"]["highWater"] == seq
        })
        .await;
        let plan_update = seen
            .iter()
            .find(|f| is_update(f, "plan"))
            .expect("plan update sent during catch-up");
        let plan_outcome = &plan_update["update"]["plan"]["outcomes"][0];
        assert_eq!(plan_outcome.get("channel").is_some(), v2, "{plan_update}");
        assert_eq!(plan_outcome.get("members").is_some(), v2, "{plan_update}");
        let plan_read = ask(
            &mut ws,
            &mut seen,
            json!({"type":"board_action","reqId":"pr","clientRequestId":"pr","action":{"action":"plan_read","input":{"boardId":board}}}),
        )
        .await;
        let read_outcome = &plan_read["value"]["boardAction"]["result"]["plan"]["outcomes"][0];
        assert_eq!(read_outcome.get("channel").is_some(), v2, "{plan_read}");
        assert_eq!(read_outcome.get("members").is_some(), v2, "{plan_read}");
        if !v2 {
            // A legacy client saving stripped outcomes plus a new one must preserve existing v2
            // outcome channel/members rather than overwriting them with defaults.
            let updated = ask(
                &mut ws,
                &mut seen,
                json!({
                    "type": "board_action",
                    "reqId": "v1-plan-edit",
                    "clientRequestId": "v1-plan-edit",
                    "action": {
                        "action": "plan_update",
                        "input": {
                            "boardId": board,
                            "expectedRevision": 1,
                            "outcomes": [
                                {"id": "o1", "text": "ship v1 edit"},
                                {"id": "o2", "text": "added by v1"}
                            ]
                        }
                    }
                }),
            )
            .await;
            assert_eq!(updated["ok"], true, "{updated}");
            let stored = h
                .host
                .board()
                .store()
                .plan_read(
                    &goat2_host_ports::board::BoardCaller::Person,
                    &goat2_contracts::BoardPlanReadInput {
                        board_id: board.clone(),
                    },
                )
                .unwrap();
            assert_eq!(stored.plan.outcomes[0].channel.as_deref(), Some("release"));
            assert_eq!(stored.plan.outcomes[0].members, vec!["@owner"]);
        }
        let channel = seen.iter().position(|f| is_update(f, "channels"));
        assert_eq!(channel.is_some(), v2, "{seen:?}");
        if let Some(i) = channel {
            assert!(i < seen.iter().position(|f| is_update(f, "event")).unwrap());
            assert_eq!(seen[i]["update"]["channels"][0]["name"], "release");
            let archived = ask(&mut ws,&mut seen,json!({"type":"board_action","reqId":"archive","clientRequestId":"archive","action":{"action":"channel","input":{"boardId":board,"op":"archive","channel":"release"}}})).await;
            assert_eq!(archived["ok"], true, "{archived}");
            if !seen
                .iter()
                .any(|f| is_update(f, "channels") && f["update"]["revision"] == 2)
            {
                until(&mut ws, &mut seen, "archive", |f| {
                    is_update(f, "channels") && f["update"]["revision"] == 2
                })
                .await;
            }
            assert!(seen.iter().any(
                |f| is_update(f, "channels") && f["update"]["channels"][0]["archived"] == true
            ));
        }
    }
}

fn blocked_input(board: &BoardId, text: &str, key: &str) -> BoardPostInput {
    serde_json::from_value(json!({
        "boardId": board, "kind": "blocked", "text": text, "clientRequestId": key
    }))
    .unwrap()
}

#[tokio::test]
async fn the_person_resolves_a_needs_you_item_and_watchers_and_reloads_see_it() {
    let h = harness().await;
    let owner = thread(&h, "owner").await;
    let board = BoardId::for_owner(&owner);
    create_board(&h, &owner).await;
    let mut status_ws = connect(&h).await;
    let mut status_seen = Vec::new();
    send(
        &mut status_ws,
        json!({"type": "subscribe_host_status", "subId": "hs"}),
    )
    .await;
    let status = until(&mut status_ws, &mut status_seen, "host_status", |f| {
        f["type"] == "host_status"
    })
    .await;
    assert_eq!(status["boardResolve"], true, "{status}");

    let blocked = h
        .host
        .board()
        .service()
        .post(
            &BoardCaller::personal_thread(owner.clone()),
            blocked_input(&board, "need the staging key", "b1"),
        )
        .await
        .unwrap()
        .event;
    // A watcher (another window) subscribed before the resolve.
    let mut watcher = connect(&h).await;
    let mut watched = Vec::new();
    let sub = ask(
        &mut watcher,
        &mut watched,
        json!({"type": "subscribe_board", "reqId": "sub", "boardId": board}),
    )
    .await;
    assert_eq!(sub["ok"], true, "{sub}");

    let mut ws = connect(&h).await;
    let mut seen = Vec::new();
    let read_only = ask(&mut ws, &mut seen, json!({"type": "board_action", "reqId": "r0", "clientRequestId": "r0",
        "action": {"action": "ack", "input": {"boardId": board, "eventId": blocked.event_id, "state": "read"}}})).await;
    assert_eq!(read_only["ok"], false, "{read_only}");
    assert_eq!(read_only["error"]["reason"], "invalid_input", "{read_only}");
    let resolved = ask(&mut ws, &mut seen, json!({"type": "board_action", "reqId": "r1", "clientRequestId": "r1",
        "action": {"action": "ack", "input": {"boardId": board, "eventId": blocked.event_id, "state": "resolved"}}})).await;
    assert_eq!(resolved["ok"], true, "{resolved}");
    let receipt = &resolved["value"]["boardAction"]["result"]["receipt"];
    assert_eq!(receipt["state"], "resolved", "{resolved}");

    let pushed = until(&mut watcher, &mut watched, "receipt", |f| {
        is_update(f, "receipt")
    })
    .await;
    assert_eq!(
        pushed["update"]["receipt"]["eventId"],
        blocked.event_id.as_str(),
        "{pushed}"
    );
    assert_eq!(pushed["update"]["receipt"]["state"], "resolved", "{pushed}");

    // A reload (a fresh read by the person) carries the resolution.
    let read = ask(
        &mut ws,
        &mut seen,
        json!({"type": "board_action", "reqId": "rd", "clientRequestId": "rd",
        "action": {"action": "read", "input": {"boardId": board}}}),
    )
    .await;
    let receipts = &read["value"]["boardAction"]["result"]["resolvedReceipts"];
    assert_eq!(receipts[0]["eventId"], blocked.event_id.as_str(), "{read}");
    assert_eq!(receipts[0]["state"], "resolved", "{read}");
}

#[tokio::test]
async fn a_watcher_always_gets_the_event_before_its_receipt() {
    let h = harness().await;
    let owner = thread(&h, "owner").await;
    let board = BoardId::for_owner(&owner);
    create_board(&h, &owner).await;
    let mut watcher = connect(&h).await;
    let mut watched = Vec::new();
    let sub = ask(
        &mut watcher,
        &mut watched,
        json!({"type": "subscribe_board", "reqId": "sub", "boardId": board}),
    )
    .await;
    assert_eq!(sub["ok"], true, "{sub}");
    let service = h.host.board().service();
    let mut last = String::new();
    // Each post is resolved right away, so a receipt often lands while the watcher is mid catch-up.
    for i in 0..20 {
        let event = service
            .post(
                &BoardCaller::personal_thread(owner.clone()),
                blocked_input(&board, "blocked", &format!("b{i}")),
            )
            .await
            .unwrap()
            .event;
        let input = serde_json::from_value(json!({
            "boardId": board, "eventId": event.event_id, "state": "resolved"
        }))
        .unwrap();
        service.ack(&BoardCaller::Person, input).await.unwrap();
        last = event.event_id.as_str().to_owned();
    }
    until(&mut watcher, &mut watched, "the last receipt", |f| {
        is_update(f, "receipt") && f["update"]["receipt"]["eventId"] == last.as_str()
    })
    .await;
    let mut sent = std::collections::HashSet::new();
    for frame in &watched {
        if is_update(frame, "event") {
            sent.insert(
                frame["update"]["event"]["eventId"]
                    .as_str()
                    .unwrap()
                    .to_owned(),
            );
        }
        if is_update(frame, "receipt") {
            let id = frame["update"]["receipt"]["eventId"].as_str().unwrap();
            assert!(
                sent.contains(id),
                "receipt for {id} came before its event: {watched:?}"
            );
        }
    }
}
