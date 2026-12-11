//! Lane goat2_c3a_remote_mcp_3_handlers: task.cancel, thread.search and host.diagnostics with
//! "host" run on the named machine over Pen 2 (they answered "not_supported" before), with the same
//! argument checks, keys and scope rules as the local calls.

use goat2_host_mcp_dispatch::HostMcp as _;
use std::sync::atomic::{AtomicUsize, Ordering};

use futures_util::{SinkExt, StreamExt};
use goat2_contracts::{HostFrame, MeshHello};
use goat2_host::api::{HostDiagnosticsArgs, TaskCancelArgs, ThreadSearchArgs};
use goat2_host::search::federated::{
    PeerDescriptor, PeerSearchClient, PeerSearchError, PeerSearchOutput,
};
use goat2_host::search::{MessageRole, SearchIndex, SearchMatch, SearchRequest, SearchResults};
use goat2_host::ws::peer::{MESH_CAP_REMOTE_CANCEL, MESH_CAP_REMOTE_DISPATCH};
use tokio_tungstenite::tungstenite::Message;

use super::delegation_delivery::connect;
use super::*;

fn cancel_args(task: &str, host: &str, reason: Option<&str>, key: Option<&str>) -> TaskCancelArgs {
    serde_json::from_value(serde_json::json!({
        "taskId": task, "host": host, "reason": reason, "clientRequestId": key,
    }))
    .unwrap()
}

/// A peer that answers mesh_hello with `caps` and then either drops every request unanswered
/// (`answer: false`) or never reads one. Counts the streams opened and the requests received.
struct ScriptedPeer {
    caps: Vec<&'static str>,
    opens: Arc<AtomicUsize>,
    frames: Arc<AtomicUsize>,
}

#[async_trait]
impl PeerDialer for ScriptedPeer {
    async fn open_rpc_stream(&self, _: &str) -> Result<OpenedPeerStream, RemoteDialError> {
        self.opens.fetch_add(1, Ordering::SeqCst);
        let (client, server) = tokio::io::duplex(1 << 16);
        let caps: Vec<String> = self.caps.iter().map(|c| (*c).to_owned()).collect();
        let frames = self.frames.clone();
        tokio::spawn(async move {
            let mut ws = tokio_tungstenite::accept_async(server).await.unwrap();
            let hello = HostFrame::MeshHello {
                hello: MeshHello {
                    protocol_version: 1,
                    min_protocol_version: 1,
                    capabilities: caps,
                    host_version: "test".into(),
                },
                machine: serde_json::from_value(
                    serde_json::json!({"nodeId":"peer-b", "name":"peer-b"}),
                )
                .unwrap(),
            };
            ws.send(Message::Text(serde_json::to_string(&hello).unwrap().into()))
                .await
                .unwrap();
            // Requests are counted and never answered: the peer may have acted, its answer is lost.
            while let Some(Ok(message)) = ws.next().await {
                if matches!(message, Message::Text(_)) {
                    frames.fetch_add(1, Ordering::SeqCst);
                    break;
                }
            }
        });
        Ok(OpenedPeerStream {
            stream: peer_io(Vec::new(), client),
            peer_node_id: "peer-b".into(),
            peer_name: "peer-b".into(),
            expect_device: Some("peer-b".into()),
        })
    }
}

fn scripted(caps: Vec<&'static str>) -> (Arc<ScriptedPeer>, Arc<AtomicUsize>, Arc<AtomicUsize>) {
    let opens = Arc::new(AtomicUsize::new(0));
    let frames = Arc::new(AtomicUsize::new(0));
    (
        Arc::new(ScriptedPeer {
            caps,
            opens: opens.clone(),
            frames: frames.clone(),
        }),
        opens,
        frames,
    )
}

/// task.cancel with host: only the launcher may cancel on the owning machine, the run ends
/// interrupted there, and the clientRequestId key answers a repeat without a second cancel.
#[tokio::test]
async fn remote_task_cancel_runs_on_the_owning_machine_for_its_launcher_only() {
    let a = make_peer("peer-a", &["peer-a", "peer-b"], manual_script()).await;
    let b = make_peer("peer-b", &["peer-a", "peer-b"], manual_script()).await;
    connect(&a, &b);
    let (_, coord) = create_active_thread(
        &a.host,
        &a.fake,
        "c3a-coord",
        "Coordinator",
        RuntimeMode::Auto,
    )
    .await;
    let (_, other) =
        create_active_thread(&a.host, &a.fake, "c3a-other", "Other", RuntimeMode::Auto).await;
    let (tid, run) = remote_launch_running(&a, &b, &coord, "c3a-cancel-1").await;

    // A thread the caller did not launch is refused on the owning machine; its run goes on.
    let refused = surface_error(
        a.host
            .mcp()
            .task_cancel(
                &other,
                cancel_args(tid.as_str(), "peer-b", None, Some("k-other")),
            )
            .await,
    );
    assert_eq!(refused.code, ErrorCode::PermissionDenied, "{refused:?}");
    assert_eq!(
        b.host.store().card(&tid).unwrap().active_run_id.as_ref(),
        Some(&run)
    );

    let args = cancel_args(tid.as_str(), "peer-b", Some("wrong task"), Some("k-cancel"));
    let cancelled = unwrap_ok(a.host.mcp().task_cancel(&coord, args.clone()).await);
    assert_eq!(cancelled["taskId"], tid.as_str(), "{cancelled}");
    assert_eq!(cancelled["cancelled"], true, "{cancelled}");
    assert_eq!(cancelled["host"], "peer-b", "{cancelled}");
    assert_eq!(cancelled["reason"], "wrong task", "{cancelled}");
    assert_eq!(
        wait_run_finished(&b.host, &tid, &run).await,
        goat2_contracts::RunOutcome::Interrupted
    );
    // The same key answers the recorded result (no second cancel), and other arguments under it
    // are refused.
    let replay = unwrap_ok(a.host.mcp().task_cancel(&coord, args).await);
    assert_eq!(replay, cancelled);
    let mismatch = surface_error(
        a.host
            .mcp()
            .task_cancel(
                &coord,
                cancel_args(tid.as_str(), "peer-b", Some("other"), Some("k-cancel")),
            )
            .await,
    );
    assert_eq!(mismatch.reason, "idempotency_mismatch", "{mismatch:?}");
    a.host.shutdown().await;
    b.host.shutdown().await;
}

/// Bad arguments and an older peer are refused before anything reaches the other machine.
#[tokio::test]
async fn remote_task_cancel_refuses_bad_input_and_older_peers_before_sending() {
    let (older, opens, frames) = scripted(vec![MESH_CAP_REMOTE_DISPATCH]);
    let a = make_peer("peer-a", &["peer-a", "peer-b"], manual_script()).await;
    a.host.set_peer_dialer(older);
    let (_, coord) = create_active_thread(
        &a.host,
        &a.fake,
        "c3a-old",
        "Coordinator",
        RuntimeMode::Auto,
    )
    .await;

    let blank = surface_error(
        a.host
            .mcp()
            .task_cancel(
                &coord,
                cancel_args("t", "peer-b", Some("  "), Some("k-blank")),
            )
            .await,
    );
    assert_eq!(blank.reason, "invalid_params", "{blank:?}");
    assert_eq!(opens.load(Ordering::SeqCst), 0, "bad input dials nobody");

    let old = surface_error(
        a.host
            .mcp()
            .task_cancel(&coord, cancel_args("t", "peer-b", None, Some("k-old")))
            .await,
    );
    assert_eq!(old.reason, "remote_outdated", "{old:?}");
    assert!(old.message.contains("Update GOAT 2"), "{}", old.message);
    // The key was released: the same call can run once the peer is updated.
    let again = surface_error(
        a.host
            .mcp()
            .task_cancel(&coord, cancel_args("t", "peer-b", None, Some("k-old")))
            .await,
    );
    assert_eq!(again.reason, "remote_outdated", "{again:?}");
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(frames.load(Ordering::SeqCst), 0, "nothing was sent");
    a.host.shutdown().await;
}

/// A cancel whose answer is lost may have run there: it is an unknown outcome, and a retry with
/// the same key answers outcome_unknown without sending a second cancel.
#[tokio::test]
async fn lost_reply_to_a_remote_cancel_keeps_its_key_and_never_sends_twice() {
    let (dropper, opens, frames) = scripted(vec![MESH_CAP_REMOTE_DISPATCH, MESH_CAP_REMOTE_CANCEL]);
    let a = make_peer("peer-a", &["peer-a", "peer-b"], manual_script()).await;
    a.host.set_peer_dialer(dropper);
    let (_, coord) = create_active_thread(
        &a.host,
        &a.fake,
        "c3a-lost",
        "Coordinator",
        RuntimeMode::Auto,
    )
    .await;
    let args = cancel_args("t", "peer-b", None, Some("k-lost"));
    let first = surface_error(a.host.mcp().task_cancel(&coord, args.clone()).await);
    assert_eq!(first.code, ErrorCode::UnknownOutcome, "{first:?}");
    assert!(!first.retryable, "{first:?}");
    assert!(
        first.message.contains("goat_thread_status"),
        "{}",
        first.message
    );
    assert_eq!(frames.load(Ordering::SeqCst), 1);
    let retry = surface_error(a.host.mcp().task_cancel(&coord, args).await);
    assert_eq!(retry.reason, "outcome_unknown", "{retry:?}");
    assert_eq!(opens.load(Ordering::SeqCst), 1, "the retry dialed nobody");
    assert_eq!(frames.load(Ordering::SeqCst), 1, "one cancel was sent");
    a.host.shutdown().await;
}

/// Answers one canned match from "peer-b" and records each request it got.
struct FakePeerSearch {
    seen: Mutex<Vec<SearchRequest>>,
    fail: Option<PeerSearchError>,
}

#[async_trait]
impl PeerSearchClient for FakePeerSearch {
    fn connected_peers(&self) -> Vec<PeerDescriptor> {
        vec![PeerDescriptor {
            peer_id: "peer-b".into(),
            device_id: "dev-b".into(),
            name: "peer-b".into(),
        }]
    }

    async fn search_peer(
        &self,
        _peer: &PeerDescriptor,
        req: SearchRequest,
    ) -> Result<PeerSearchOutput, PeerSearchError> {
        self.seen.lock().unwrap().push(req);
        if let Some(err) = &self.fail {
            return Err(err.clone());
        }
        let hit = |i: usize| SearchMatch {
            thread_id: ThreadId::new(format!("remote-{i}")),
            project_id: None,
            title: format!("kittiwake {i}"),
            status: goat2_contracts::ThreadStatus::Idle,
            updated_at: "2026-12-08T00:00:00Z".into(),
            archived: false,
            source: goat2_contracts::ThreadSearchSource::Title,
            snippet: format!("kittiwake {i}"),
            message_id: None,
            message_created_at: None,
            run_id: None,
            kind: None,
            side_chat: None,
            host: None,
            host_name: None,
            context: None,
        };
        Ok(PeerSearchOutput {
            peer_id: "peer-b".into(),
            device_id: "dev-b".into(),
            host_name: Some("peer-b".into()),
            results: SearchResults {
                matches: (0..3).map(hit).collect(),
                total: 3,
                truncated: false,
                next_offset: None,
                index_complete: true,
                progress: None,
                peer_warnings: Vec::new(),
                unavailable_hosts: Vec::new(),
                local_only: false,
            },
        })
    }
}

fn search_args(value: serde_json::Value) -> ThreadSearchArgs {
    serde_json::from_value(value).unwrap()
}

/// thread.search with host runs on that machine's index with the caller's explicit scope only:
/// this thread's own project is never carried over, short queries and cursors past the peer's scan
/// limit are refused, and its hits name the machine.
#[tokio::test]
async fn remote_thread_search_keeps_the_scope_explicit_and_names_the_machine() {
    let a = make_peer("peer-a", &["peer-a", "peer-b"], manual_script()).await;
    let fake = Arc::new(FakePeerSearch {
        seen: Mutex::new(Vec::new()),
        fail: None,
    });
    let index = SearchIndex::open(a._dir.path()).unwrap();
    index.set_peer_search(fake.clone());
    a.host.set_search(index);
    let (_, user) = create_active_thread(
        &a.host,
        &a.fake,
        "c3a-search",
        "Searcher",
        RuntimeMode::Auto,
    )
    .await;
    let bot = create_bot_thread(&a.host, &a.fake, "c3a-bot").await;

    for (caller, value) in [
        // A person's thread with neither: its own project is a project of this machine.
        (
            &user,
            serde_json::json!({"query": "kittiwake", "host": "peer-b"}),
        ),
        // allProjects: false names the caller's project, for a bot too.
        (
            &bot,
            serde_json::json!({"query": "kittiwake", "host": "peer-b", "allProjects": false}),
        ),
        (
            &user,
            serde_json::json!({"query": "k", "host": "peer-b", "allProjects": true}),
        ),
        (
            &user,
            serde_json::json!({"query": "kittiwake", "host": "peer-b", "allProjects": true, "cursor": "1000"}),
        ),
        // W4-1: a thread or subtree of that machine needs its threadId (the caller's is this machine's).
        (
            &user,
            serde_json::json!({"query": "kittiwake", "host": "peer-b", "scope": "subtree"}),
        ),
        (
            &user,
            serde_json::json!({"query": "kittiwake", "host": "peer-b", "scope": "project"}),
        ),
    ] {
        let refused = surface_error(a.host.mcp().thread_search(caller, search_args(value)).await);
        assert_eq!(refused.reason, "invalid_params", "{refused:?}");
    }
    assert!(
        fake.seen.lock().unwrap().is_empty(),
        "refused searches reach no peer"
    );

    let page = unwrap_ok(
        a.host
            .mcp()
            .thread_search(
                &user,
                search_args(serde_json::json!({
                    "query": "kittiwake", "host": "peer-b", "allProjects": true, "limit": 2
                })),
            )
            .await,
    );
    assert_eq!(page["returned"], 2, "{page}");
    assert_eq!(page["hits"][0]["host"], "dev-b", "{page}");
    assert_eq!(page["threads"][0]["host"], "dev-b", "{page}");
    assert_eq!(page["nextCursor"], "2", "{page}");
    let next = unwrap_ok(
        a.host
            .mcp().thread_search(
                &user,
                search_args(serde_json::json!({
                    "query": "kittiwake", "host": "peer-b", "allProjects": true, "limit": 2, "cursor": "2"
                })),
            )
            .await,
    );
    assert_eq!(next["returned"], 1, "{next}");
    assert_eq!(next["hits"][0]["threadId"], "remote-2", "{next}");
    assert!(next["nextCursor"].is_null(), "{next}");

    // A project of that machine and a bot's default (all projects) are carried as asked.
    unwrap_ok(
        a.host
            .mcp().thread_search(
                &user,
                search_args(serde_json::json!({"query": "kittiwake", "host": "peer-b", "projectId": "proj-b"})),
            )
            .await,
    );
    unwrap_ok(
        a.host
            .mcp()
            .thread_search(
                &bot,
                search_args(serde_json::json!({"query": "kittiwake", "host": "peer-b"})),
            )
            .await,
    );
    let seen = fake.seen.lock().unwrap().clone();
    assert_eq!(seen.len(), 4);
    assert_eq!(seen[0].project_ids, None);
    assert_eq!((seen[0].offset, seen[0].limit), (0, 3), "page and one more");
    assert_eq!(seen[1].limit, 5);
    assert_eq!(
        seen[2].project_ids.as_deref().map(|p| p
            .iter()
            .map(|id| id.as_str().to_owned())
            .collect::<Vec<_>>()),
        Some(vec!["proj-b".to_owned()])
    );
    assert_eq!(seen[3].project_ids, None);

    // W4-1 remote: a subtree of that machine travels as its root, which the peer walks; message
    // filters, several hits and context travel too (search_threads.scoped/1).
    let subtree = unwrap_ok(
        a.host
            .mcp().thread_search(
                &user,
                search_args(serde_json::json!({
                    "query": "kittiwake", "host": "peer-b", "scope": "subtree", "threadId": "remote-root"
                })),
            )
            .await,
    );
    assert_eq!(subtree["scope"], "subtree", "{subtree}");
    assert_eq!(subtree["threadId"], "remote-root", "{subtree}");
    assert!(subtree.get("localOnly").is_none(), "{subtree}");
    unwrap_ok(
        a.host
            .mcp()
            .thread_search(
                &user,
                search_args(serde_json::json!({
                    "query": "kittiwake", "host": "peer-b", "scope": "all",
                    "since": "2026-12-01", "until": "2026-12-02", "role": "user", "context": 2
                })),
            )
            .await,
    );
    let seen = fake.seen.lock().unwrap().clone();
    assert_eq!(seen.len(), 6);
    let root = seen[4].scope_root.clone().expect("subtree root sent");
    assert_eq!(root.thread_id.as_str(), "remote-root");
    assert!(root.subtree);
    assert_eq!(
        seen[4].thread_ids, None,
        "the peer resolves its own lineage"
    );
    assert_eq!((seen[4].hits_per_thread, seen[4].context), (5, 1));
    assert_eq!(
        seen[5].message_after.as_deref(),
        Some("2026-12-01T00:00:00.000000Z")
    );
    assert_eq!(
        seen[5].message_before.as_deref(),
        Some("2026-12-03T00:00:00.000000Z")
    );
    assert_eq!(seen[5].roles, Some(vec![MessageRole::User]));
    assert_eq!(seen[5].context, 2);
    assert_eq!(seen[5].project_ids, None);

    let unknown = surface_error(
        a.host
            .mcp().thread_search(
                &user,
                search_args(serde_json::json!({"query": "kittiwake", "host": "peer-z", "allProjects": true})),
            )
            .await,
    );
    assert_eq!(unknown.reason, "peer_unavailable", "{unknown:?}");
    a.host.shutdown().await;
}

/// An older machine without thread search is told to update, not answered with an empty page.
#[tokio::test]
async fn remote_thread_search_on_an_older_peer_asks_for_an_update() {
    let a = make_peer("peer-a", &["peer-a", "peer-b"], manual_script()).await;
    let index = SearchIndex::open(a._dir.path()).unwrap();
    index.set_peer_search(Arc::new(FakePeerSearch {
        seen: Mutex::new(Vec::new()),
        fail: Some(PeerSearchError::Unsupported),
    }));
    a.host.set_search(index);
    let (_, user) = create_active_thread(
        &a.host,
        &a.fake,
        "c3a-old-search",
        "Searcher",
        RuntimeMode::Auto,
    )
    .await;
    let old = surface_error(
        a.host
            .mcp().thread_search(
                &user,
                search_args(serde_json::json!({"query": "kittiwake", "host": "peer-b", "allProjects": true})),
            )
            .await,
    );
    assert_eq!(old.reason, "remote_outdated", "{old:?}");
    a.host.shutdown().await;
}

/// host.diagnostics with host reads the owning machine's snapshot (no rescans for another machine)
/// and an older peer is told to update before anything is sent.
#[tokio::test]
async fn remote_host_diagnostics_reads_the_owning_machine_read_only() {
    let a = make_peer("peer-a", &["peer-a", "peer-b"], manual_script()).await;
    let b = make_peer("peer-b", &["peer-a", "peer-b"], manual_script()).await;
    connect(&a, &b);
    let (_, coord) = create_active_thread(
        &a.host,
        &a.fake,
        "c3a-diag",
        "Coordinator",
        RuntimeMode::Auto,
    )
    .await;
    let args = |value: serde_json::Value| -> HostDiagnosticsArgs {
        serde_json::from_value(value).unwrap()
    };

    let remote = unwrap_ok(
        a.host
            .mcp()
            .mcp_host_diagnostics(
                &coord,
                args(serde_json::json!({"host": "peer-b", "logLimit": 5, "minLogLevel": "info"})),
            )
            .await,
    );
    assert_eq!(remote["host"], "peer-b", "{remote}");
    for key in [
        "collectedAt",
        "pressure",
        "disk",
        "admission",
        "hostLog",
        "recentLogs",
    ] {
        assert!(
            remote.get(key).is_some(),
            "remote snapshot lacks {key}: {remote}"
        );
    }
    // The snapshot is peer-b's own: its host log lives in peer-b's data dir.
    let log_path = remote["hostLog"]["path"].as_str().unwrap();
    assert!(
        log_path.starts_with(b._dir.path().to_str().unwrap()),
        "{log_path} is not under peer-b's data dir"
    );

    let rescan = surface_error(
        a.host
            .mcp()
            .mcp_host_diagnostics(
                &coord,
                args(serde_json::json!({"host": "peer-b", "rescanStrays": true})),
            )
            .await,
    );
    assert_eq!(rescan.reason, "invalid_params", "{rescan:?}");
    let bad_limit = surface_error(
        a.host
            .mcp()
            .mcp_host_diagnostics(
                &coord,
                args(serde_json::json!({"host": "peer-b", "logLimit": 0})),
            )
            .await,
    );
    assert_eq!(bad_limit.reason, "invalid_params", "{bad_limit:?}");

    let (older, _, frames) = scripted(vec![MESH_CAP_REMOTE_DISPATCH]);
    a.host.set_peer_dialer(older);
    let old = surface_error(
        a.host
            .mcp()
            .mcp_host_diagnostics(&coord, args(serde_json::json!({"host": "peer-b"})))
            .await,
    );
    assert_eq!(old.reason, "remote_outdated", "{old:?}");
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(frames.load(Ordering::SeqCst), 0, "nothing was sent");
    a.host.shutdown().await;
    b.host.shutdown().await;
}
