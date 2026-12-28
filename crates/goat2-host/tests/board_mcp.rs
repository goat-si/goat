//! Thread boards over MCP (board W2 C02-MCP): the ten `board.*` paths are reached only through the
//! meta tools (`goat_describe`, `goat_call`, `goat_run`) and never grow `tools/list`; the host resolves
//! the caller and its trust partition; the owner and its direct children share the owner's tree board;
//! a thread moved under the owner only in the sidebar (#6059 `organizedParentThreadId`) sees nothing
//! until `board.join`, then only what was posted after it joined, and a `board.leave` ends access,
//! waits and old replays.

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_mcp_dispatch::HostMcp as _;
use goat2_host_testkit as _;

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::{
    BoardId, ClientFrame, EngineConfig, FollowUpMode, ItemId, LogEvent, ModelSelection, ParentRef,
    RuntimeMode, ThreadChanged, ThreadCreated, ThreadId, ThreadKind,
};
use goat2_host::api::{Caller, ErrorCode, McpGrant, McpHost, SurfaceResult, WsHost};
use goat2_host::config::{EngineChoice, HostConfig};
use goat2_host::core::Host;

use goat2_host::engine::fake::{FakeCall, FakeEngine, FakeScript};
use goat2_host::mcp::Service;
use goat2_host::mcp::circuit_breaker::{CircuitBreakerConfig, McpCircuitBreaker};
use goat2_host_mcp_dispatch::mcp::extra_dispatch::test_support::*;
use goat2_host_ports::board::BoardStore as _;
use goat2_host_ports::board::{BoardEffects, PostOutcome, TombstoneOutcome};
use serde_json::{Value, json};

const BOARD_PATHS: [&str; 10] = [
    "board.read",
    "board.post",
    "board.wait",
    "board.ack",
    "board.channel",
    "board.members",
    "board.join",
    "board.leave",
    "board.plan.read",
    "board.plan.update",
];

// ------------------------------------------------------------------ in-process rig

struct Rig {
    host: Host,
    codex: FakeEngine,
    _data: tempfile::TempDir,
    workspace: tempfile::TempDir,
    service: Service,
    breaker: McpCircuitBreaker,
}

/// A thread with a live run and the grant its engine holds.
struct Agent {
    id: ThreadId,
    caller: Caller,
    grant: McpGrant,
}

fn grant_for(thread: &ThreadId, caller: &Caller) -> McpGrant {
    McpGrant {
        thread_id: thread.clone(),
        process_generation: caller.process_generation,
        host_generation: 1,
        model_id: None,
        screen_capable: true,
        driver_kind: Some("codex".into()),
        provider_instance_id: Some("codex".into()),
        code_mode_setting: goat2_contracts::ProviderCodeMode::Auto,
        agent_tool_listing: goat2_contracts::AgentToolListing::Core,
        client: None,
        aside_turn: None,
    }
}

fn board_of(owner: &Agent) -> String {
    BoardId::for_owner(&owner.id).as_str().to_owned()
}

/// Stands in for the actor-wake lane's listener: records the threads a committed post wakes.
#[derive(Default)]
struct Wakes(
    std::sync::Mutex<Vec<ThreadId>>,
    std::sync::Mutex<Vec<ThreadId>>,
);

impl BoardEffects for Wakes {
    fn post_committed(&self, _: &BoardId, outcome: &PostOutcome) {
        self.1
            .lock()
            .unwrap()
            .extend(outcome.deliveries.iter().map(|d| d.thread_key.clone()));
        self.0
            .lock()
            .unwrap()
            .extend(outcome.woken.iter().map(|(_, thread)| thread.clone()));
    }

    fn tombstoned(&self, _: &BoardId, _: &TombstoneOutcome) {}
}

impl Rig {
    async fn new() -> Self {
        let (host, codex, data) = make_host().await;
        let service =
            Service::for_test(Arc::new(goat2_host_mcp_dispatch::McpSurface(host.clone())));
        Self {
            host,
            codex,
            _data: data,
            workspace: tempfile::tempdir().unwrap(),
            service,
            breaker: McpCircuitBreaker::new(CircuitBreakerConfig::default()).unwrap(),
        }
    }

    async fn start(&self, key: &str, parent: Option<&Agent>) -> Agent {
        self.start_in(key, parent, RuntimeMode::FullAccess).await
    }

    async fn start_in(&self, key: &str, parent: Option<&Agent>, mode: RuntimeMode) -> Agent {
        let cwd = self.workspace.path().display().to_string();
        let (id, caller) = start_thread_with_parent_and_mode(
            &self.host,
            &self.codex,
            key,
            &cwd,
            parent.map(|p| p.id.clone()),
            "go",
            mode,
        )
        .await;
        let grant = grant_for(&id, &caller);
        Agent { id, caller, grant }
    }

    /// One `goat_call` through the whole router (decode, validation, policy, dispatch).
    async fn goat_call(&self, who: &Agent, path: &str, args: Value) -> SurfaceResult {
        self.service
            .call(
                &self.breaker,
                who.grant.clone(),
                "surface.call",
                json!({"path": path, "args": args}),
            )
            .await
    }

    async fn ok(&self, who: &Agent, path: &str, args: Value) -> Value {
        match self.goat_call(who, path, args.clone()).await {
            SurfaceResult::Ok { value, .. } => value,
            other => panic!("{path} {args}: {other:?}"),
        }
    }

    /// The refusal's reason and details.
    async fn refused(&self, who: &Agent, path: &str, args: Value) -> (String, Value) {
        match self.goat_call(who, path, args.clone()).await {
            SurfaceResult::Error { error } => (error.reason, error.details.unwrap_or(Value::Null)),
            other => panic!("{path} {args} should be refused: {other:?}"),
        }
    }

    async fn post(&self, who: &Agent, board: &str, text: &str, key: &str) -> Value {
        self.ok(
            who,
            "board.post",
            json!({"boardId": board, "kind": "progress", "text": text, "clientRequestId": key}),
        )
        .await
    }

    async fn read_texts(&self, who: &Agent, board: &str) -> Vec<(u64, String)> {
        let read = self.ok(who, "board.read", json!({"boardId": board})).await;
        read["events"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| {
                (
                    e["seq"].as_u64().unwrap(),
                    e["text"].as_str().unwrap().to_owned(),
                )
            })
            .collect()
    }

    async fn high_water(&self, who: &Agent, board: &str) -> (u64, String) {
        let read = self.ok(who, "board.read", json!({"boardId": board})).await;
        (
            read["highWater"].as_u64().unwrap(),
            read["epoch"].as_str().unwrap().to_owned(),
        )
    }

    /// Records a sidebar move (#6059): `thread` is shown under `parent`; its lineage is unchanged.
    fn organize_under(&self, thread: &ThreadId, parent: &ThreadId) {
        self.host
            .store()
            .append(
                thread,
                vec![LogEvent::ThreadChanged(Box::new(ThreadChanged {
                    organized_parent_thread_id: Some(Some(parent.clone())),
                    ..Default::default()
                }))],
            )
            .unwrap();
    }

    /// A thread made in the store only (no run): for callers the router cannot reach without a live
    /// engine, the host handler is called directly with the host-made caller.
    fn create_thread(&self, id: &str, parent: Option<&ThreadId>, kind: ThreadKind) -> Caller {
        let engine: EngineConfig = serde_json::from_value(json!({"providerInstanceId":"codex","modelSelection":{"instanceId":"codex","model":"test"},"runtimeMode":"full-access","cwd":"/"})).unwrap();
        let thread = ThreadId::from(id);
        self.host
            .store()
            .create(
                &thread,
                ThreadCreated {
                    capability_ceiling: None,
                    kind: kind.clone(),
                    title: id.into(),
                    project_id: None,
                    bot_id: (kind == ThreadKind::Bot)
                        .then(|| goat2_contracts::BotId::from("board-bot")),
                    parent: parent.map(|p| ParentRef {
                        thread_id: p.clone(),
                        by_item_id: ItemId::from("item"),
                        wake_policy: Default::default(),
                    }),
                    launched_by: None,
                    side_chat_of: None,
                    forked_from: None,
                    engine_ref: None,
                    workspace: None,
                    client_request_id: None,
                    request_hash: None,
                    engine,
                    follow_up_mode: FollowUpMode::Steer,
                    bot_work_kind: None,
                    google_workspace_connectors: None,
                },
            )
            .unwrap();
        Caller {
            thread_id: thread,
            ..self_caller_template()
        }
    }

    async fn direct(&self, caller: &Caller, path: &str, args: Value) -> SurfaceResult {
        self.host
            .mcp()
            .dispatch_extra(caller, path, args)
            .await
            .expect("board paths are host extra paths")
    }
}

fn self_caller_template() -> Caller {
    Caller {
        thread_id: ThreadId::from("unused"),
        run_id: goat2_contracts::RunId::from("run-direct"),
        process_generation: 1,
        kind: ThreadKind::Worker,
    }
}

/// Whether the board exists in the store (read without any thread's call, which could create it).
fn board_exists(rig: &Rig, board: &str) -> bool {
    rig.host
        .board()
        .store()
        .summary(&BoardId::new(board))
        .unwrap()
        .is_some()
}

fn reason(result: &SurfaceResult) -> String {
    match result {
        SurfaceResult::Error { error } => error.reason.clone(),
        other => panic!("expected a refusal: {other:?}"),
    }
}

// ------------------------------------------------------------------ membership matrix

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn tree_board_lazy_creation_lineage_and_forged_fields() {
    let rig = Rig::new().await;
    let owner = rig.start("owner", None).await;
    let child = rig.start("child", Some(&owner)).await;
    let stranger = rig.start("stranger", None).await;
    let board = board_of(&owner);

    // Nothing exists until the tree uses it; a stranger cannot make or see it.
    assert!(
        rig.host
            .board()
            .store()
            .summary(&BoardId::new(&board))
            .unwrap()
            .is_none()
    );
    let (why, _) = rig
        .refused(&stranger, "board.read", json!({"boardId": board}))
        .await;
    assert_eq!(why, "not_found");
    assert!(
        rig.host
            .board()
            .store()
            .summary(&BoardId::new(&board))
            .unwrap()
            .is_none()
    );

    // A direct child's first call creates the owner's board and enrols it with full history.
    let first = rig.read_texts(&child, &board).await;
    assert!(
        first.iter().all(|(_, text)| text == "A member joined."),
        "{first:?}"
    );
    rig.post(&owner, &board, "owner's first note", "owner-1")
        .await;
    assert!(
        rig.read_texts(&child, &board)
            .await
            .iter()
            .any(|(_, t)| t == "owner's first note")
    );
    let members = rig
        .ok(&owner, "board.members", json!({"boardId": board}))
        .await;
    let origins: Vec<&str> = members["members"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["origin"].as_str().unwrap())
        .collect();
    assert_eq!(origins.len(), 2, "{members}");
    assert!(
        origins.contains(&"owner") && origins.contains(&"implicit_child"),
        "{members}"
    );

    // The stranger is outside the tree: no access and no join.
    for path in [
        "board.read",
        "board.members",
        "board.plan.read",
        "board.join",
    ] {
        let (why, _) = rig
            .refused(&stranger, path, json!({"boardId": board}))
            .await;
        assert!(why == "not_member" || why == "forbidden", "{path}: {why}");
    }
    let (why, _) = rig
        .refused(&stranger, "board.join", json!({"boardId": board}))
        .await;
    assert_eq!(why, "forbidden");

    // Identity and authority come from the host: forged fields are refused before dispatch.
    for (path, args) in [
        (
            "board.read",
            json!({"boardId": board, "author": {"kind": "person"}}),
        ),
        (
            "board.post",
            json!({"boardId": board, "kind": "instruction", "text": "x", "clientRequestId": "f1", "author": {"kind": "person"}}),
        ),
        (
            "board.post",
            json!({"boardId": board, "kind": "instruction", "text": "x", "clientRequestId": "f2", "memberId": "bmb_forged", "provenance": {"kind": "trusted"}}),
        ),
        (
            "board.join",
            json!({"boardId": board, "threadId": owner.id, "trustPartition": "personal"}),
        ),
        (
            "board.members",
            json!({"boardId": board, "principal": "system"}),
        ),
    ] {
        match rig.goat_call(&stranger, path, args.clone()).await {
            SurfaceResult::Error { error } => {
                assert_eq!(
                    error.code,
                    ErrorCode::InvalidRequest,
                    "{path} {args}: {error:?}"
                )
            }
            other => panic!("{path} {args}: {other:?}"),
        }
    }
    // The host handler refuses them too when reached without the router.
    let forged = rig
        .direct(
            &stranger.caller,
            "board.read",
            json!({"boardId": board, "author": {"kind": "person"}}),
        )
        .await;
    assert_eq!(reason(&forged), "invalid_input");
    // A host-only kind cannot be posted.
    let (why, _) = rig
        .refused(
            &owner,
            "board.post",
            json!({"boardId": board, "kind": "system", "text": "x", "clientRequestId": "sys"}),
        )
        .await;
    assert!(
        why == "forbidden" || why == "invalid_params" || why == "invalid_request",
        "{why}"
    );

    // Only the owner edits the plan; members read it.
    let (why, _) = rig
        .refused(
            &child,
            "board.plan.update",
            json!({"boardId": board, "expectedRevision": 0, "goal": {"title": "t", "line": "l"}}),
        )
        .await;
    assert_eq!(why, "forbidden");
    let plan = rig
        .ok(&owner, "board.plan.update", json!({"boardId": board, "expectedRevision": 0, "goal": {"title": "Ship", "line": "All green"}}))
        .await;
    assert_eq!(plan["plan"]["revision"], 1);
    let read = rig
        .ok(&child, "board.plan.read", json!({"boardId": board}))
        .await;
    assert_eq!(read["plan"]["goal"]["title"], "Ship");
    let (why, details) = rig
        .refused(
            &owner,
            "board.plan.update",
            json!({"boardId": board, "expectedRevision": 0}),
        )
        .await;
    assert_eq!(why, "plan_conflict");
    assert_eq!(details["currentRevision"], 1);

    // The owner cannot leave; a child that leaves is not enrolled again by using the board.
    let (why, _) = rig
        .refused(&owner, "board.leave", json!({"boardId": board}))
        .await;
    assert_eq!(why, "forbidden");
    rig.ok(&child, "board.leave", json!({"boardId": board}))
        .await;
    let (why, _) = rig
        .refused(&child, "board.read", json!({"boardId": board}))
        .await;
    assert_eq!(why, "not_member");
    rig.post(&owner, &board, "after the child left", "owner-2")
        .await;
    let joined = rig
        .ok(&child, "board.join", json!({"boardId": board}))
        .await;
    assert_eq!(joined["membership"]["origin"], "explicit_join");
    assert_eq!(joined["membership"]["membershipGeneration"], 2);
    let texts = rig.read_texts(&child, &board).await;
    assert!(
        texts
            .iter()
            .all(|(_, t)| t != "owner's first note" && t != "after the child left"),
        "{texts:?}"
    );

    // A member's own upload is not copied onto the owner's board: a typed refusal naming the owner.
    let (why, details) = rig
        .refused(&child, "board.post", json!({"boardId": board, "kind": "progress", "text": "see file", "attachmentIds": ["att_childupload1"], "clientRequestId": "att-1"}))
        .await;
    assert_eq!(why, "attachment_rejected");
    assert_eq!(details["boardOwnerThreadId"], owner.id.as_str());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn membership_boundary_local_worker_replay_after_rejoin() {
    use goat2_host_ports::board::{BoardCaller, BoardService as _};

    let rig = Rig::new().await;
    let owner = rig.start("owner", None).await;
    let child = rig.start("child", Some(&owner)).await;
    let board = board_of(&owner);
    let post = json!({"boardId": board, "kind": "progress", "text": "first generation",
                      "clientRequestId": "prior-post"});
    let first = rig.ok(&child, "board.post", post.clone()).await;
    assert_eq!(first["replayed"], false);
    rig.ok(&child, "board.leave", json!({"boardId": board}))
        .await;
    let joined = rig
        .ok(&child, "board.join", json!({"boardId": board}))
        .await;
    assert_eq!(joined["membership"]["membershipGeneration"], 2);
    let before = rig.high_water(&owner, &board).await;
    let (why, details) = rig.refused(&child, "board.post", post.clone()).await;
    assert_eq!(why, "history_blocked");
    assert!(details.get("eventId").is_none());

    // The same boundary must hold before the local MCP post-result screen.
    let replay = rig
        .host
        .board()
        .service()
        .post(
            &BoardCaller::personal_thread(child.id.clone()),
            serde_json::from_value(post).unwrap(),
        )
        .await;
    assert_eq!(
        replay.unwrap_err().code(),
        goat2_contracts::BoardErrorCode::HistoryBlocked
    );
    assert_eq!(rig.high_water(&owner, &board).await, before);
    let current = rig
        .post(&child, &board, "second generation", "current")
        .await;
    let retry = rig
        .post(&child, &board, "second generation", "current")
        .await;
    assert_eq!(retry["replayed"], true);
    assert_eq!(retry["event"], current["event"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sidebar_reparent_grants_nothing_until_join_and_leave_revokes_waits_and_replays() {
    let rig = Rig::new().await;
    let wakes = Arc::new(Wakes::default());
    rig.host
        .board()
        .effects()
        .register_wake_listener(wakes.clone());
    let owner = rig.start("owner", None).await;
    let moved = rig.start("moved", None).await;
    let board = board_of(&owner);
    rig.post(&owner, &board, "secret plan before the move", "before-1")
        .await;

    // #6059: shown under the owner in the sidebar, with no execution lineage.
    rig.organize_under(&moved.id, &owner.id);
    let card = rig.host.store().card(&moved.id).unwrap();
    assert_eq!(
        card.organized_parent_thread_id,
        Some(Some(owner.id.clone()))
    );
    assert!(card.parent.is_none() && card.launched_by.is_none());

    let (high, epoch) = rig.high_water(&owner, &board).await;
    for (path, args) in [
        ("board.read", json!({"boardId": board})),
        ("board.members", json!({"boardId": board})),
        ("board.plan.read", json!({"boardId": board})),
        (
            "board.post",
            json!({"boardId": board, "kind": "progress", "text": "hi", "clientRequestId": "m0"}),
        ),
        (
            "board.wait",
            json!({"boardId": board, "epoch": epoch, "afterSeq": 0}),
        ),
        (
            "board.ack",
            json!({"boardId": board, "eventId": "bev_x", "state": "read"}),
        ),
        ("board.leave", json!({"boardId": board})),
    ] {
        let (why, _) = rig.refused(&moved, path, args).await;
        assert_eq!(why, "not_member", "{path}");
    }
    // Using the board did not enrol it.
    let members = rig
        .ok(
            &owner,
            "board.members",
            json!({"boardId": board, "includeInactive": true}),
        )
        .await;
    assert_eq!(members["members"].as_array().unwrap().len(), 1, "{members}");

    // A display parent is no authority by itself (an agent may set its own): a thread below the
    // owner's runtime mode cannot join even when placed under it.
    let lower = rig.start_in("lower", None, RuntimeMode::Auto).await;
    rig.organize_under(&lower.id, &owner.id);
    let (why, details) = rig
        .refused(&lower, "board.join", json!({"boardId": board}))
        .await;
    assert_eq!(why, "forbidden");
    assert!(details.to_string().contains("runtime mode"), "{details}");

    // Explicit join: joinedAtSeq is the committed high water + 1, a first generation.
    let joined = rig
        .ok(&moved, "board.join", json!({"boardId": board}))
        .await;
    let joined_at = joined["membership"]["joinedAtSeq"].as_u64().unwrap();
    assert_eq!(joined_at, high + 1, "{joined}");
    assert_eq!(joined["membership"]["origin"], "explicit_join");
    assert_eq!(joined["membership"]["membershipGeneration"], 1);
    // Joining again changes nothing.
    let again = rig
        .ok(&moved, "board.join", json!({"boardId": board}))
        .await;
    assert_eq!(
        again["membership"]["memberId"],
        joined["membership"]["memberId"]
    );

    // Pre-join history stays hidden from read and wait, from a cursor of 0 too.
    let texts = rig.read_texts(&moved, &board).await;
    assert!(texts.iter().all(|(seq, _)| *seq >= joined_at), "{texts:?}");
    assert!(
        texts.iter().all(|(_, t)| !t.contains("secret plan")),
        "{texts:?}"
    );
    rig.post(&owner, &board, "after the join", "after-1").await;
    let waited = rig
        .ok(
            &moved,
            "board.wait",
            json!({"boardId": board, "epoch": epoch, "afterSeq": 0}),
        )
        .await;
    assert_eq!(waited["status"], "ready", "{waited}");
    let seen = serde_json::to_string(&waited["events"]).unwrap();
    assert!(
        seen.contains("after the join") && !seen.contains("secret plan"),
        "{waited}"
    );

    // The member posts, then parks a wait; leaving cancels the waiter and ends access at once.
    let mine = rig.post(&moved, &board, "member note", "m-1").await;
    let mine_seq = mine["event"]["seq"].as_u64().unwrap();
    let (high, _) = rig.high_water(&owner, &board).await;
    let parked = rig
        .ok(
            &moved,
            "board.wait",
            json!({"boardId": board, "epoch": epoch, "afterSeq": high, "timeoutMs": 600000}),
        )
        .await;
    assert_eq!(parked["status"], "parked", "{parked}");
    let left = rig
        .ok(&moved, "board.leave", json!({"boardId": board}))
        .await;
    assert_eq!(left["cancelledWaiters"], 1, "{left}");
    rig.post(&owner, &board, "nobody waits for this", "after-leave")
        .await;
    assert!(
        !wakes.0.lock().unwrap().contains(&moved.id),
        "a left member was woken"
    );
    let owed = rig
        .host
        .board()
        .store()
        .pending_wakes(&BoardId::new(&board))
        .unwrap();
    assert!(
        owed.iter().all(|(_, thread)| thread != &moved.id),
        "{owed:?}"
    );
    for (path, args) in [
        ("board.read", json!({"boardId": board})),
        (
            "board.wait",
            json!({"boardId": board, "epoch": epoch, "afterSeq": high}),
        ),
        (
            "board.post",
            json!({"boardId": board, "kind": "progress", "text": "member note", "clientRequestId": "m-1"}),
        ),
    ] {
        let (why, _) = rig.refused(&moved, path, args).await;
        assert_eq!(why, "not_member", "{path}");
    }

    // Re-join: a new generation that sees only later events; replaying the old request id returns
    // nothing from before (neither the event nor its id).
    let rejoined = rig
        .ok(&moved, "board.join", json!({"boardId": board}))
        .await;
    assert_eq!(rejoined["membership"]["membershipGeneration"], 2);
    let rejoined_at = rejoined["membership"]["joinedAtSeq"].as_u64().unwrap();
    assert!(rejoined_at > mine_seq);
    let (why, details) = rig
        .refused(&moved, "board.post", json!({"boardId": board, "kind": "progress", "text": "member note", "clientRequestId": "m-1"}))
        .await;
    assert_eq!(why, "history_blocked");
    assert!(!details.to_string().contains("member note"), "{details}");
    let (why, details) = rig
        .refused(&moved, "board.post", json!({"boardId": board, "kind": "progress", "text": "a different note", "clientRequestId": "m-1"}))
        .await;
    assert_eq!(why, "idempotency_conflict");
    assert!(details.get("eventId").is_none(), "{details}");
    let texts = rig.read_texts(&moved, &board).await;
    assert!(
        texts.iter().all(|(seq, _)| *seq >= rejoined_at),
        "{texts:?}"
    );
    assert!(
        texts
            .iter()
            .all(|(_, t)| t != "member note" && !t.contains("secret plan")),
        "{texts:?}"
    );

    // The owner's own replay still answers with its event.
    let replay = rig.post(&owner, &board, "after the join", "after-1").await;
    assert_eq!(replay["replayed"], true);
}

/// #6220: a thread that moves itself under an owner that never used its board (`thread.organize`
/// reparent) joins that board, which the join creates `board_only`, and both sides post to each other.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_thread_moved_under_an_owner_without_a_board_joins_it_and_both_post() {
    let rig = Rig::new().await;
    let owner = rig.start("owner", None).await;
    let moved = rig.start("moved", None).await;
    let board = board_of(&owner);

    rig.ok(
        &moved,
        "thread.organize",
        json!({"action": "reparent", "parentThreadId": owner.id, "clientRequestId": "move-1"}),
    )
    .await;
    let card = rig.host.store().card(&moved.id).unwrap();
    assert_eq!(
        card.organized_parent_thread_id,
        Some(Some(owner.id.clone()))
    );
    assert!(card.parent.is_none() && card.launched_by.is_none());
    assert!(!board_exists(&rig, &board), "nothing used the board yet");

    // Before the join, a missing board says how it comes to exist.
    let (why, details) = rig
        .refused(&moved, "board.read", json!({"boardId": board}))
        .await;
    assert_eq!(why, "not_found");
    assert!(
        details["message"].as_str().unwrap().contains("board.join"),
        "{details}"
    );
    assert!(!board_exists(&rig, &board));

    let joined = rig
        .ok(&moved, "board.join", json!({"boardId": board}))
        .await;
    assert_eq!(joined["membership"]["origin"], "explicit_join", "{joined}");
    assert!(board_exists(&rig, &board));
    assert_eq!(
        rig.host
            .board()
            .store()
            .wake_policy(&BoardId::new(&board))
            .unwrap(),
        Some(goat2_host_ports::board::BoardEffectiveWakePolicy::BoardOnly)
    );

    let members = rig
        .ok(&moved, "board.members", json!({"boardId": board}))
        .await;
    let owner_member = members["members"]
        .as_array()
        .unwrap()
        .iter()
        .find(|member| member["origin"] == "owner")
        .map(|member| member["memberId"].clone())
        .unwrap_or_else(|| panic!("no owner member: {members}"));
    let moved_member = joined["membership"]["memberId"].clone();

    rig.ok(
        &moved,
        "board.post",
        json!({"boardId": board, "kind": "progress", "text": "handoff from the moved thread", "to": [owner_member], "clientRequestId": "moved-1"}),
    )
    .await;
    rig.ok(
        &owner,
        "board.post",
        json!({"boardId": board, "kind": "instruction", "text": "reply from the owner", "to": [moved_member], "clientRequestId": "owner-1"}),
    )
    .await;
    for (who, sees) in [
        (&owner, "handoff from the moved thread"),
        (&moved, "reply from the owner"),
    ] {
        let texts = rig.read_texts(who, &board).await;
        assert!(texts.iter().any(|(_, text)| text == sees), "{texts:?}");
    }
}

/// #6220: a join refused by any check (not under the owner, a lower runtime mode, another trust
/// partition) never creates the board it names.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_join_never_creates_an_unused_board() {
    let rig = Rig::new().await;
    let owner = rig.start("owner", None).await;
    let board = board_of(&owner);

    let stranger = rig.start("stranger", None).await;
    let (why, _) = rig
        .refused(&stranger, "board.join", json!({"boardId": board}))
        .await;
    assert_eq!(why, "forbidden");
    assert!(!board_exists(&rig, &board));

    let lower = rig.start_in("lower", None, RuntimeMode::Auto).await;
    rig.organize_under(&lower.id, &owner.id);
    let (why, details) = rig
        .refused(&lower, "board.join", json!({"boardId": board}))
        .await;
    assert_eq!(why, "forbidden");
    assert!(details.to_string().contains("runtime mode"), "{details}");
    assert!(!board_exists(&rig, &board));

    let external = rig.create_thread(
        &format!(
            "{}c6220",
            goat2_contracts::DISCORD_CONVERSATION_THREAD_PREFIX
        ),
        None,
        ThreadKind::Worker,
    );
    rig.organize_under(&external.thread_id, &owner.id);
    let refused = rig
        .direct(&external, "board.join", json!({"boardId": board}))
        .await;
    match refused {
        SurfaceResult::Error { error } => assert_eq!(error.reason, "forbidden", "{error:?}"),
        other => panic!("{other:?}"),
    }
    assert!(!board_exists(&rig, &board));

    // Using a board tool without joining creates nothing either.
    let (why, _) = rig
        .refused(&lower, "board.read", json!({"boardId": board}))
        .await;
    assert_eq!(why, "not_found");
    assert!(!board_exists(&rig, &board));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cross_partition_threads_cannot_open_join_or_use_a_personal_board() {
    let rig = Rig::new().await;
    let owner = rig.start("owner", None).await;
    let board = board_of(&owner);
    // A channel conversation started under the owner: a direct child by lineage, but external.
    let external = rig.create_thread(
        &format!("{}c02", goat2_contracts::DISCORD_CONVERSATION_THREAD_PREFIX),
        Some(&owner.id),
        ThreadKind::Worker,
    );
    let ext_board = BoardId::for_owner(&external.thread_id);
    let ext_child = rig.create_thread(
        "external_child",
        Some(&external.thread_id),
        ThreadKind::Worker,
    );
    let SurfaceResult::Ok { value, .. } = rig
        .direct(&ext_child, "board.members", json!({"boardId":ext_board}))
        .await
    else {
        panic!("external tree must have its own board");
    };
    for table in ["members", "roster"] {
        let rows = value[table].as_array().unwrap();
        assert_eq!(rows.len(), 2);
        assert!(
            rows.iter()
                .all(|row| row.get("hostName").is_none() && row.get("alias").is_none())
        );
    }
    // Its first use cannot create the personal owner's board.
    let refused = rig
        .direct(&external, "board.read", json!({"boardId": board}))
        .await;
    assert_eq!(reason(&refused), "forbidden");
    assert!(
        rig.host
            .board()
            .store()
            .summary(&BoardId::new(&board))
            .unwrap()
            .is_none()
    );

    rig.post(&owner, &board, "personal note", "p-1").await;
    for path in ["board.read", "board.join", "board.members"] {
        let refused = rig.direct(&external, path, json!({"boardId": board})).await;
        assert_eq!(reason(&refused), "forbidden", "{path}");
    }
    let refused = rig
        .direct(
            &external,
            "board.post",
            json!({"boardId": board, "kind": "progress", "text": "x", "clientRequestId": "e-1"}),
        )
        .await;
    assert_eq!(reason(&refused), "forbidden");
    let members = rig
        .ok(
            &owner,
            "board.members",
            json!({"boardId": board, "includeInactive": true}),
        )
        .await;
    assert_eq!(members["members"].as_array().unwrap().len(), 1, "{members}");

    // An external thread moved under the owner in the sidebar cannot join either.
    let moved_external = rig.create_thread(
        &format!(
            "{}c02b",
            goat2_contracts::DISCORD_CONVERSATION_THREAD_PREFIX
        ),
        None,
        ThreadKind::Worker,
    );
    rig.organize_under(&moved_external.thread_id, &owner.id);
    let refused = rig
        .direct(&moved_external, "board.join", json!({"boardId": board}))
        .await;
    assert_eq!(reason(&refused), "forbidden");

    // A personal thread moved under the owner joins; a personal child made in the store is enrolled.
    let moved = rig.create_thread("thr_c02_moved_personal", None, ThreadKind::Worker);
    rig.organize_under(&moved.thread_id, &owner.id);
    let joined = rig
        .direct(&moved, "board.join", json!({"boardId": board}))
        .await;
    assert!(matches!(joined, SurfaceResult::Ok { .. }), "{joined:?}");
    let child = rig.create_thread(
        "thr_c02_child_personal",
        Some(&owner.id),
        ThreadKind::Worker,
    );
    let read = rig
        .direct(&child, "board.read", json!({"boardId": board}))
        .await;
    match read {
        SurfaceResult::Ok { value, .. } => {
            assert!(value.to_string().contains("personal note"), "{value}")
        }
        other => panic!("{other:?}"),
    }
}

// ------------------------------------------------------------------ the meta tools over HTTP

const TEST_UI_TOKEN: &str = "board-c02-ui-token-0123456789";

async fn start_test_host(dir: &Path, engine: FakeEngine) -> goat2_host::server::Running {
    let cfg = HostConfig {
        data_dir: dir.to_path_buf(),
        port: 0,
        ui_token: Some(TEST_UI_TOKEN.into()),
        engine: EngineChoice::Fake,
        codex_bin: None,
        claude_bin: None,
        grok_bin: None,
        fx_bin: None,
        antigravity_bin: None,
        exit_on_stdin_close: false,
        owner: Default::default(),
        owner_id: None,
    };
    // Another test's host may still hold the data-dir lock for a moment: retry, bounded.
    let mut retry = tokio::time::interval(Duration::from_millis(50));
    tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            retry.tick().await;
            match goat2_host::server::start_with_engine(cfg.clone(), Some(Arc::new(engine.clone())))
                .await
            {
                Ok(running) => return running,
                Err(goat2_host::server::StartError::AlreadyRunning { .. }) => {}
                Err(err) => panic!("failed to start test host: {err}"),
            }
        }
    })
    .await
    .expect("test host started within 30 s")
}

async fn mcp_post(client: &reqwest::Client, url: &str, token: &str, body: Value) -> Value {
    let resp = client
        .post(url)
        .header("Authorization", format!("Bearer {token}"))
        .header("Accept", "application/json, text/event-stream")
        .json(&body)
        .send()
        .await
        .expect("POST /mcp");
    assert_eq!(resp.status(), reqwest::StatusCode::OK);
    resp.json::<Value>().await.expect("parse MCP JSON")
}

async fn tool(
    client: &reqwest::Client,
    url: &str,
    token: &str,
    name: &str,
    arguments: Value,
) -> Value {
    let resp = mcp_post(
        client,
        url,
        token,
        json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": name, "arguments": arguments}}),
    )
    .await;
    let text = resp["result"]["content"][0]["text"]
        .as_str()
        .expect("MCP content text");
    serde_json::from_str(goat2_contracts::untrusted::untrusted_tool_json_text(text))
        .expect("surface envelope")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn board_paths_ride_the_meta_tools_without_growing_tools_list() {
    let _helper = goat2_host::screen::test_support::ensure_helper();
    let dir = tempfile::tempdir().unwrap();
    let engine = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    let running = start_test_host(dir.path(), engine.clone()).await;
    let mut providers = running.host.watch_providers();
    tokio::time::timeout(Duration::from_secs(10), providers.wait_for(Option::is_some))
        .await
        .expect("providers snapshot")
        .expect("providers watch");
    let owner = running
        .host
        .command(ClientFrame::StartThread {
            additional_workspace_roots: None,
            context_records: None,
            interaction_mode: None,
            attachments: None,
            machine: None,
            req_id: "r1".into(),
            client_request_id: "board-owner".into(),
            kind: ThreadKind::User,
            title: Some("Board owner".into()),
            bot_id: None,
            parent: None,
            side_chat_of: None,
            model_selection: Some(ModelSelection {
                instance_id: "codex".into(),
                model: "gpt-6.1-terra".into(),
                options: None,
            }),
            runtime_mode: Some(RuntimeMode::FullAccess),
            cwd: Some(dir.path().display().to_string()),
            text: Some("Use the board".into()),
            mode: None,
            workspace_strategy: None,
            project_id: None,
        })
        .await
        .expect("start thread")
        .thread_id
        .expect("thread id");
    let mut poll = tokio::time::interval(Duration::from_millis(15));
    let token = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            poll.tick().await;
            let calls = engine.calls();
            let turned = calls
                .iter()
                .any(|c| matches!(c, FakeCall::Turn { thread_id, .. } if thread_id == &owner));
            if turned
                && let Some(token) = calls.into_iter().rev().find_map(|c| match c {
                    FakeCall::Start {
                        thread_id,
                        mcp_token,
                        ..
                    } if thread_id == owner => Some(mcp_token),
                    _ => None,
                })
            {
                break token;
            }
        }
    })
    .await
    .expect("the engine received the owner's MCP token and turn");
    // The engine's Layer 1 probe (codex without native Code Mode), recorded before the first
    // tools/list so the frozen listing includes goat_run.
    let grant = running.host.mcp().grant(&token).expect("owner grant");
    running
        .host
        .mcp_state()
        .code_mode_probes()
        .record_engine_probe(&owner, grant.process_generation, false, "board-test".into());
    let client = reqwest::Client::new();
    let url = running.ready.mcp_url.clone();

    // tools/list: the fixed meta tools only; no board tool, name or signature anywhere in it.
    let listed = mcp_post(
        &client,
        &url,
        &token,
        json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}),
    )
    .await;
    let names: Vec<&str> = listed["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    assert!(
        names.contains(&"goat_call")
            && names.contains(&"goat_describe")
            && names.contains(&"goat_run"),
        "{names:?}"
    );
    assert!(
        !listed.to_string().contains("board"),
        "tools/list mentions a board path: {names:?}"
    );

    // goat_describe finds all ten with their schemas.
    let described = tool(
        &client,
        &url,
        &token,
        "goat_describe",
        json!({"paths": BOARD_PATHS}),
    )
    .await;
    assert_eq!(described["status"], "ok", "{described}");
    let text = described.to_string();
    for path in BOARD_PATHS {
        assert!(text.contains(path), "{path} missing from {described}");
    }
    let full = tool(
        &client,
        &url,
        &token,
        "goat_describe",
        json!({"path": "board.post", "detail": "full"}),
    )
    .await;
    assert!(full.to_string().contains("clientRequestId"), "{full}");

    // goat_call reaches every path's handler (a board refusal is a handler's answer too).
    let board = BoardId::for_owner(&owner).as_str().to_owned();
    let posted = tool(&client, &url, &token, "goat_call", json!({"path": "board.post", "args": {"boardId": board, "kind": "instruction", "text": "build it", "clientRequestId": "http-1"}})).await;
    assert_eq!(posted["status"], "ok", "{posted}");
    let event_id = posted["value"]["event"]["eventId"]
        .as_str()
        .unwrap()
        .to_owned();
    let read = tool(
        &client,
        &url,
        &token,
        "goat_call",
        json!({"path": "board.read", "args": {"boardId": board}}),
    )
    .await;
    let epoch = read["value"]["epoch"].as_str().unwrap().to_owned();
    let calls: [(&str, Value, &str); 10] = [
        ("board.read", json!({"boardId": board}), "ok"),
        (
            "board.post",
            json!({"boardId": board, "kind": "instruction", "text": "build it", "clientRequestId": "http-1"}),
            "ok",
        ),
        (
            "board.wait",
            json!({"boardId": board, "epoch": epoch, "afterSeq": 0}),
            "ok",
        ),
        // The owner is not a recipient of its own post: the handler's own refusal.
        (
            "board.ack",
            json!({"boardId": board, "eventId": event_id, "state": "read"}),
            "invalid_input",
        ),
        (
            "board.channel",
            json!({"boardId": board, "op":"list"}),
            "ok",
        ),
        ("board.members", json!({"boardId": board}), "ok"),
        ("board.join", json!({"boardId": board}), "ok"),
        ("board.leave", json!({"boardId": board}), "forbidden"),
        ("board.plan.read", json!({"boardId": board}), "ok"),
        (
            "board.plan.update",
            json!({"boardId": board, "expectedRevision": 0, "outcomes": [{"id": "a", "text": "done"}]}),
            "ok",
        ),
    ];
    for (path, args, expect) in &calls {
        let answer = tool(
            &client,
            &url,
            &token,
            "goat_call",
            json!({"path": path, "args": args}),
        )
        .await;
        if *expect == "ok" {
            assert_eq!(answer["status"], "ok", "{path}: {answer}");
        } else {
            assert_eq!(answer["error"]["reason"], *expect, "{path}: {answer}");
        }
    }

    // goat_run: the same paths from a code cell; every *.wait is refused inside a cell.
    let script = format!(
        "const out = {{}};\n\
const calls = {calls};\n\
for (const [p, a] of calls) {{ try {{ out[p] = {{ ok: await goat.call(p, a) }}; }} catch (e) {{ out[p] = {{ err: String((e && (e.reason || e.code || e.message)) || e) }}; }} }}\n\
return out;",
        calls = json!(
            calls
                .iter()
                .filter(|(p, _, _)| *p != "board.wait")
                .map(|(p, a, _)| {
                    let mut a = a.clone();
                    if *p == "board.plan.update" {
                        a["expectedRevision"] = json!(1);
                    }
                    json!([p, a])
                })
                .collect::<Vec<_>>()
        )
    );
    let cell = tool(&client, &url, &token, "goat_run", json!({"code": script})).await;
    assert_eq!(cell["status"], "ok", "{cell}");
    assert_eq!(cell["value"]["status"], "completed", "{cell}");
    let out = &cell["value"]["value"];
    for path in [
        "board.read",
        "board.post",
        "board.members",
        "board.join",
        "board.plan.read",
        "board.plan.update",
    ] {
        assert!(out[path]["ok"].is_object(), "{path} in goat_run: {cell}");
    }
    for path in ["board.ack", "board.leave"] {
        assert!(out[path]["err"].is_string(), "{path} in goat_run: {cell}");
    }
    let waited = tool(
        &client,
        &url,
        &token,
        "goat_run",
        json!({"code": format!("return await goat.call(\"board.wait\", {});", json!({"boardId": board, "epoch": epoch, "afterSeq": 0}))}),
    )
    .await;
    assert_eq!(waited["value"]["status"], "failed", "{waited}");
    assert_eq!(waited["value"]["innerCallsTotal"], 0, "{waited}");
    assert!(
        waited["value"]["error"]["message"]
            .as_str()
            .is_some_and(|m| m.contains("board.wait")),
        "board.wait must be refused inside a cell: {waited}"
    );

    running.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_wait_parks_only_when_board_wakes_are_delivered() {
    let rig = Rig::new().await;
    let owner = rig.start("owner", None).await;
    let child = rig.start("child", Some(&owner)).await;
    let board = board_of(&owner);
    rig.post(&owner, &board, "start", "start").await;
    let (high, epoch) = rig.high_water(&child, &board).await;

    // A started host delivers board wakes: the actor-wake lane registers its wake listener at start.
    assert!(rig.host.board().effects().has_wake_listener());
    // A host whose wake delivery is not running: a wait with nothing ready parks nothing and says so,
    // even with a live view listening (a WebSocket board subscription registers a plain listener),
    // since live views wake nobody.
    assert!(rig.host.board().effects().take_wake_listeners() >= 1);
    let viewer = rig
        .host
        .board()
        .effects()
        .register(Arc::new(Wakes::default()));
    assert!(!rig.host.board().effects().has_wake_listener());
    let (why, _) = rig
        .refused(
            &child,
            "board.wait",
            json!({"boardId": board, "epoch": epoch, "afterSeq": high}),
        )
        .await;
    assert_eq!(why, "board_wake_unavailable");
    assert!(rig.host.board().effects().unregister(viewer));
    rig.post(&owner, &board, "no waiter is owed this", "owed-check")
        .await;
    let owed = rig
        .host
        .board()
        .store()
        .pending_wakes(&BoardId::new(&board))
        .unwrap();
    assert!(owed.is_empty(), "{owed:?}");
    // A wait with events ready still answers.
    let ready = rig
        .ok(
            &child,
            "board.wait",
            json!({"boardId": board, "epoch": epoch, "afterSeq": high}),
        )
        .await;
    assert_eq!(ready["status"], "ready", "{ready}");

    // With wake delivery registered the wait parks, and a matching post wakes the child.
    let wakes = Arc::new(Wakes::default());
    rig.host
        .board()
        .effects()
        .register_wake_listener(wakes.clone());
    let (high, _) = rig.high_water(&child, &board).await;
    let parked = rig
        .ok(
            &child,
            "board.wait",
            json!({"boardId": board, "epoch": epoch, "afterSeq": high}),
        )
        .await;
    assert_eq!(parked["status"], "parked", "{parked}");
    rig.post(&owner, &board, "your turn", "wake-1").await;
    assert_eq!(
        wakes.0.lock().unwrap().as_slice(),
        std::slice::from_ref(&child.id)
    );
    let owed = rig
        .host
        .board()
        .store()
        .pending_wakes(&BoardId::new(&board))
        .unwrap();
    assert_eq!(
        owed.len(),
        1,
        "the wake stays owed until the host confirms it: {owed:?}"
    );
}

async fn frozen_board(rig: &Rig) -> (Caller, BoardId, Value) {
    let owner = rig.create_thread("thr_board_bot", None, ThreadKind::Bot);
    let board = BoardId::for_owner(&owner.thread_id);
    let worker = rig.create_thread(
        "thr_board_worker",
        Some(&owner.thread_id),
        ThreadKind::Worker,
    );
    assert!(matches!(
        rig.direct(&worker, "board.read", json!({"boardId": board}))
            .await,
        SurfaceResult::Ok { .. }
    ));
    rig.host.bot_admission().freeze(rig._data.path()).unwrap();
    let post = json!({"boardId":board, "kind":"progress", "text":"during move", "clientRequestId":"frozen"});
    (worker, board, post)
}

#[tokio::test]
async fn hub_freeze_refuses_worker_mcp_post_before_commit() {
    let rig = Rig::new().await;
    let (worker, board, post) = frozen_board(&rig).await;
    let before = rig.host.board().store().summary(&board).unwrap();
    let create = rig
        .direct(
            &worker,
            "board.channel",
            json!({"boardId":board,"op":"create","channel":"blocked"}),
        )
        .await;
    assert_eq!(reason(&create), "board_frozen");
    let join_frozen = rig
        .direct(
            &worker,
            "board.join",
            json!({"boardId":board,"alias":"late-joiner","channels":["blocked"]}),
        )
        .await;
    assert_eq!(reason(&join_frozen), "board_frozen");
    assert!(matches!(
        rig.direct(
            &worker,
            "board.channel",
            json!({"boardId":board,"op":"list"})
        )
        .await,
        SurfaceResult::Ok { .. }
    ));
    let result = rig.direct(&worker, "board.post", post.clone()).await;
    assert_eq!(reason(&result), "board_frozen");
    assert!(matches!(result, SurfaceResult::Error { error } if error.retryable));
    assert_eq!(rig.host.board().store().summary(&board).unwrap(), before);
    rig.host.bot_admission().thaw(rig._data.path()).unwrap();
    assert!(matches!(
        rig.direct(&worker, "board.post", post).await,
        SurfaceResult::Ok { .. }
    ));
}

/// #6220 review: a join that would create a bot's unused board takes the same Hub write admission as
/// a post, so a frozen Hub creates nothing and the retry after the thaw joins.
#[tokio::test]
async fn hub_freeze_refuses_a_join_that_would_create_a_bot_board() {
    let rig = Rig::new().await;
    // The owner's own (LocalOwner) main bot is in the personal partition, so a personal thread
    // moved under its session thread may join; nothing used the board yet.
    let bot = rig
        .host
        .bots_snapshot()
        .into_iter()
        .find(|bot| bot.role == goat2_contracts::BotRole::Main)
        .expect("the main bot");
    let board = BoardId::for_owner(&bot.session_thread_id);
    let moved = rig.create_thread("thr_join_moved", None, ThreadKind::Worker);
    rig.organize_under(&moved.thread_id, &bot.session_thread_id);
    assert!(rig.host.board().store().summary(&board).unwrap().is_none());
    rig.host.bot_admission().freeze(rig._data.path()).unwrap();
    let join = json!({"boardId": board});
    let result = rig.direct(&moved, "board.join", join.clone()).await;
    assert_eq!(reason(&result), "board_frozen", "{result:?}");
    assert!(matches!(result, SurfaceResult::Error { error } if error.retryable));
    assert!(rig.host.board().store().summary(&board).unwrap().is_none());
    rig.host.bot_admission().thaw(rig._data.path()).unwrap();
    let joined = rig.direct(&moved, "board.join", join).await;
    assert!(matches!(joined, SurfaceResult::Ok { .. }), "{joined:?}");
    assert!(rig.host.board().store().summary(&board).unwrap().is_some());
}

#[tokio::test]
async fn hub_freeze_refuses_person_ws_post_before_commit() {
    use futures_util::{SinkExt, StreamExt};
    use tokio_tungstenite::tungstenite::Message;
    let rig = Rig::new().await;
    let (worker, board, post) = frozen_board(&rig).await;
    let before = rig.host.board().store().summary(&board).unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/ws?token=ui-token", listener.local_addr().unwrap());
    let app = goat2_host::ws::router(Arc::new(rig.host.clone()));
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let (mut ws, _) = tokio_tungstenite::connect_async(url).await.unwrap();
    let join_frame = json!({"type":"board_action","reqId":"join-frozen","clientRequestId":"join-frozen",
        "action":{"action":"join_thread","boardId":board,"threadId":worker.thread_id,"alias":"frozen-alias"}});
    ws.send(Message::text(join_frame.to_string()))
        .await
        .unwrap();
    let join_reply = tokio::time::timeout(Duration::from_secs(10), async {
        while let Some(Ok(msg)) = ws.next().await {
            if let Message::Text(text) = msg {
                let value: Value = serde_json::from_str(&text).unwrap();
                if value["reqId"] == "join-frozen" {
                    return value;
                }
            }
        }
        panic!("connection closed");
    })
    .await
    .unwrap();
    assert_eq!(join_reply["ok"], false, "{join_reply}");
    assert_eq!(join_reply["error"]["retryable"], true, "{join_reply}");
    let frame = json!({"type":"board_action","reqId":"post","clientRequestId":"post",
        "action":{"action":"post","input":post}});
    ws.send(Message::text(frame.to_string())).await.unwrap();
    let reply = tokio::time::timeout(Duration::from_secs(10), async {
        while let Some(Ok(msg)) = ws.next().await {
            if let Message::Text(text) = msg {
                let value: Value = serde_json::from_str(&text).unwrap();
                if value["reqId"] == "post" {
                    return value;
                }
            }
        }
        panic!("connection closed");
    })
    .await
    .unwrap();
    server.abort();
    assert_eq!(reply["ok"], false, "{reply}");
    assert_eq!(reply["error"]["retryable"], true, "{reply}");
    assert_eq!(rig.host.board().store().summary(&board).unwrap(), before);
}

#[test]
fn review_wait_cancelled_mcp_call_keeps_hub_admission_until_commit() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .max_blocking_threads(1)
        .build()
        .unwrap();
    runtime.block_on(async {
        let rig = Rig::new().await;
        let (worker, board, post) = frozen_board(&rig).await;
        let gate = rig.host.bot_admission();
        gate.thaw(rig._data.path()).unwrap();
        let (ready, started) = tokio::sync::oneshot::channel();
        let (release, held) = std::sync::mpsc::channel();
        let blocker = tokio::task::spawn_blocking(move || {
            ready.send(()).unwrap();
            let _ = held.recv_timeout(Duration::from_secs(30));
        });
        started.await.unwrap();
        {
            let call = rig.direct(&worker, "board.post", post);
            tokio::pin!(call);
            assert!(futures_util::poll!(&mut call).is_pending());
        }
        let freeze = gate.freeze(rig._data.path());
        release.send(()).unwrap();
        blocker.await.unwrap();
        assert!(
            freeze.is_err(),
            "cancelled call released the Hub ticket before the write"
        );
        let mut tick = tokio::time::interval(Duration::from_millis(10));
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                tick.tick().await;
                if rig
                    .host
                    .board()
                    .store()
                    .summary(&board)
                    .unwrap()
                    .unwrap()
                    .high_water
                    >= 3
                    && gate.freeze(rig._data.path()).is_ok()
                {
                    break;
                }
            }
        })
        .await
        .expect("post commits and releases the Hub ticket");
    });
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn channels_mentions_precise_reads_and_live_roster_through_mcp() {
    let rig = Rig::new().await;
    let wakes = Arc::new(Wakes::default());
    rig.host
        .board()
        .effects()
        .register_wake_listener(wakes.clone());
    let owner = rig.start("owner", None).await;
    let release = rig.start("release", Some(&owner)).await;
    let bugs = rig.start("bugs", Some(&owner)).await;
    let board = board_of(&owner);
    let idle = rig.create_thread("idle_worker", Some(&owner.id), ThreadKind::Worker);
    assert!(matches!(
        rig.direct(&idle, "board.read", json!({"boardId":board}))
            .await,
        SurfaceResult::Ok { .. }
    ));
    for (agent, name, alias) in [(&release, "release", "shipper"), (&bugs, "bugs", "triage")] {
        rig.ok(
            &owner,
            "board.channel",
            json!({"boardId":board,"op":"create","channel":name}),
        )
        .await;
        rig.ok(agent, "board.join", json!({"boardId":board,"alias":alias}))
            .await;
        rig.ok(
            agent,
            "board.channel",
            json!({"boardId":board,"op":"subscribe","channel":name}),
        )
        .await;
    }
    let list = rig
        .ok(
            &owner,
            "board.channel",
            json!({"boardId":board,"op":"list"}),
        )
        .await;
    assert_eq!(list["channels"].as_array().unwrap().len(), 2);
    let (high, epoch) = rig.high_water(&owner, &board).await;
    for (agent, filter) in [
        (&release, json!({"scope":"doorbell"})),
        (
            &bugs,
            json!({"channels":["#BUGS","triage"], "scope":"doorbell"}),
        ),
    ] {
        let parked = rig
            .ok(
                agent,
                "board.wait",
                json!({"boardId":board,"epoch":epoch,"afterSeq":high,"filter":filter}),
            )
            .await;
        assert_eq!(parked["status"], "parked");
        if agent.id == bugs.id {
            assert_eq!(
                parked["waiter"]["filter"]["channels"],
                json!(["bugs", "triage"])
            );
        }
    }
    let sent = rig.ok(&owner,"board.post",json!({"boardId":board,"kind":"progress","to":["#release"],"outcomeId":"o1","text":"ship","clientRequestId":"post1"})).await;
    assert_eq!(sent["event"]["channel"], "release");
    assert_eq!(*wakes.0.lock().unwrap(), std::slice::from_ref(&release.id));
    let seq = &sent["event"]["seq"];
    let tail = rig
        .ok(
            &owner,
            "board.read",
            json!({"boardId":board,"tail":1,"channel":"release"}),
        )
        .await;
    assert_eq!(tail["events"], json!([sent["event"]]));
    let exact = rig
        .ok(&owner, "board.read", json!({"boardId":board,"seqs":[seq]}))
        .await;
    assert_eq!(exact["events"], tail["events"]);
    let compact = rig
        .ok(
            &owner,
            "board.read",
            json!({"boardId":board,"compact":true,"channel":"release"}),
        )
        .await;
    assert_eq!(compact["events"][0]["outcomeId"], "o1");
    assert!(compact.to_string().len() <= 8192);
    let roster = rig
        .ok(&owner, "board.members", json!({"boardId":board}))
        .await;
    let find = |alias: &str| {
        roster["roster"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["alias"] == alias)
            .unwrap()
            .clone()
    };
    assert_eq!(find("idle-worker")["status"], "waiting");
    assert_eq!(find("shipper")["status"], "working");
    assert!(find("shipper")["hostName"].is_string());
    // A manually muted roster row from the store must survive the live-card overlay,
    // even while its engine is running. Done auto-muting is exercised below.
    let mut muted: goat2_contracts::BoardMembersResult =
        serde_json::from_value(roster.clone()).unwrap();
    let slot = muted
        .members
        .iter()
        .position(|m| m.thread_key == release.id)
        .unwrap();
    muted.members[slot].muted = true;
    muted.members[slot].status = Some(goat2_contracts::BoardMemberStatus::Muted);
    muted.roster[slot].muted = true;
    muted.roster[slot].status = goat2_contracts::BoardMemberStatus::Muted;
    goat2_host_ports::board::enrich_members(&rig.host, &mut muted, true);
    assert_eq!(
        muted.members[slot].status,
        Some(goat2_contracts::BoardMemberStatus::Muted)
    );
    assert_eq!(
        muted.roster[slot].status,
        goat2_contracts::BoardMemberStatus::Muted
    );
    assert!(muted.members.iter().all(|m| m.host_name.is_none()));
    assert!(muted.roster.iter().all(|m| m.host_name.is_none()));
    let direct=rig.ok(&owner,"board.post",json!({"boardId":board,"kind":"instruction","text":"confirm","to":["@shipper"],"clientRequestId":"post2"})).await;
    assert_eq!(direct["event"]["to"][0], find("shipper")["memberId"]);
    let done = rig.ok(&release,"board.post",json!({"boardId":board,"kind":"done","text":"ready","to":["@owner"],"clientRequestId":"post3"})).await;
    let owner_row = roster["members"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["origin"] == "owner")
        .unwrap();
    assert_eq!(done["event"]["to"][0], owner_row["memberId"]);
    wakes.1.lock().unwrap().clear();
    rig.ok(&owner,"board.post",json!({"boardId":board,"kind":"progress","channel":"release","text":"next","clientRequestId":"post4"})).await;
    assert!(wakes.1.lock().unwrap().is_empty());
    assert_eq!(*wakes.0.lock().unwrap(), std::slice::from_ref(&release.id));
    let result = rig
        .ok(&owner, "board.members", json!({"boardId":board}))
        .await;
    for table in ["roster", "members"] {
        let row = result[table]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["alias"] == "shipper")
            .unwrap();
        assert_eq!(row["status"], "done");
        assert_eq!(row["muted"], true);
        assert_eq!(row["lastPostSeq"], done["event"]["seq"]);
    }
    rig.ok(&owner,"board.post",json!({"boardId":board,"kind":"progress","channel":"bugs","text":"verify","clientRequestId":"post5"})).await;
    assert_eq!(
        *wakes.0.lock().unwrap(),
        [release.id.clone(), bugs.id.clone()]
    );
    rig.ok(
        &release,
        "board.channel",
        json!({"boardId":board,"op":"unsubscribe","channel":"release"}),
    )
    .await;
    rig.ok(
        &owner,
        "board.channel",
        json!({"boardId":board,"op":"archive","channel":"release"}),
    )
    .await;
    let list = rig
        .ok(
            &owner,
            "board.channel",
            json!({"boardId":board,"op":"list","includeArchived":true}),
        )
        .await;
    let archived = list["channels"]
        .as_array()
        .unwrap()
        .iter()
        .find(|ch| ch["name"] == "release")
        .unwrap();
    assert_eq!(archived["archived"], true);
    assert_eq!(archived["subscribers"], json!([]));
}
