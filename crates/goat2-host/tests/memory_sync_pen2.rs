//! Integration tests for Pen 2 `/mesh/memory` multi-device memory sync:
//! - Access gate: refuses `/mesh/memory` when `memory_sync_enabled = false` or unauthorized peer.
//! - Bidirectional convergence over live WebSocket (`peer_router` + `serve_peers` + `run_client_sync_round`).
//! - 3-device out-of-order LWW convergence + store-and-forward relay + deterministic `conflicts/` loser.
//! - Unsynced paths (`threads/<id>.md`, `projects/local-*.md`) stay strictly local.

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;

use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use goat2_contracts::{ClientFrame, MachineRef};
use goat2_host::api::WsHost;
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::fake::{FakeEngine, FakeScript};
use goat2_host::memory::links::{PeerSyncOutcome, run_client_sync_round};
use goat2_host::pen_links::{Bindings, PeerTransport, PenLinks, TransportFuture};
use goat2_host::remote_links::RemoteLinks;
use goat2_host::stall::StallRecorder;
use goat2_host::store::LaneAStore;
use goat2_host::ws::WsOptions;
use goat2_host::ws::peer::{
    PEER_MEMORY_PATH, Peer, PeerAccess, PeerIo, PeerRole, peer_io, peer_router, serve_peers,
};
use goat2_mesh::pen::{ServiceTarget, SnapshotMember};
use serde_json::json;
use tokio::sync::mpsc;
use tokio_tungstenite::WebSocketStream;

async fn setup_sync_host(
    name: &str,
    sync_enabled: bool,
) -> (
    Arc<Host>,
    Arc<PeerAccess>,
    mpsc::Sender<(PeerIo, Peer)>,
    MachineRef,
    tempfile::TempDir,
) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_path_buf();
    let opts = HostOptions {
        memory_sample: Duration::from_secs(3600),
        ..HostOptions::new(path.clone(), 1, "ui-token".into(), "/tmp".into())
    };
    let (store, _) = LaneAStore::open(&path).unwrap();
    let stall = StallRecorder::open(&path).unwrap();
    let fake = FakeEngine::new(FakeScript::default());
    let host = Arc::new(Host::open(opts, Arc::new(store), Arc::new(fake), stall).unwrap());
    host.start(&[]).await.unwrap();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let machine = loop {
        if let Some(m) = host.this_machine() {
            break m;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for host.this_machine()"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    };
    let set_sync: ClientFrame = serde_json::from_value(json!({
        "type": "update_settings",
        "reqId": format!("sync-{name}"),
        "clientRequestId": format!("sync-{name}"),
        "memorySyncEnabled": sync_enabled
    }))
    .unwrap();
    host.command(set_sync).await.unwrap();
    let access = PeerAccess::new(format!("pen-self-{name}"));
    let (tx, rx) = mpsc::channel::<(PeerIo, Peer)>(16);
    let router = peer_router(host.clone(), access.clone(), WsOptions::default());
    tokio::spawn(serve_peers(rx, router));
    (host, access, tx, machine, dir)
}

async fn dial_memory_stream(
    server_tx: &mpsc::Sender<(PeerIo, Peer)>,
    caller_node_id: &str,
    caller_name: &str,
) -> Result<WebSocketStream<tokio::io::DuplexStream>, tokio_tungstenite::tungstenite::Error> {
    let (client_io, server_io) = tokio::io::duplex(256 * 1024);
    server_tx
        .send((
            peer_io(Vec::new(), server_io),
            Peer {
                node_id: caller_node_id.to_owned(),
                name: caller_name.to_owned(),
            },
        ))
        .await
        .expect("deliver peer stream");
    let (ws, _) =
        tokio_tungstenite::client_async(format!("ws://goat2{PEER_MEMORY_PATH}"), client_io).await?;
    Ok(ws)
}

#[tokio::test]
async fn peer_memory_route_refuses_when_disabled_or_unauthorized() {
    let (_host_off, access_off, tx_off, _mach_off, _d1) = setup_sync_host("off", false).await;
    access_off.set_members(BTreeSet::from(["pen-peer-a".to_owned()]));
    // Sync disabled -> HTTP 403 handshake failure with explicit disabled reason header.
    let disabled_err = dial_memory_stream(&tx_off, "pen-peer-a", "Peer A")
        .await
        .expect_err("disabled memory_sync must reject /mesh/memory");
    match disabled_err {
        tokio_tungstenite::tungstenite::Error::Http(resp) => {
            assert_eq!(resp.status().as_u16(), 403);
            assert_eq!(
                resp.headers()
                    .get("x-goat2-memory-sync-reason")
                    .and_then(|v| v.to_str().ok()),
                Some("disabled")
            );
        }
        other => panic!("expected HTTP 403 response, got {other:?}"),
    }

    let (_host_on, access_on, tx_on, _mach_on, _d2) = setup_sync_host("on", true).await;
    // Stranger not in PeerAccess -> plain HTTP 403 without leaking sync state.
    let unauth_err = dial_memory_stream(&tx_on, "pen-stranger", "Stranger")
        .await
        .expect_err("unauthorized peer must be rejected on /mesh/memory");
    match unauth_err {
        tokio_tungstenite::tungstenite::Error::Http(resp) => {
            assert_eq!(resp.status().as_u16(), 403);
            assert!(
                resp.headers().get("x-goat2-memory-sync-reason").is_none(),
                "unauthorized peer must not receive memory sync reason header"
            );
        }
        other => panic!("expected HTTP 403 response, got {other:?}"),
    }
    let _ = access_on;
}

#[tokio::test]
async fn three_hosts_converge_via_pen2_relay_and_keep_private_paths_local() {
    let (host_a, access_a, _tx_a, _mach_a, _da) = setup_sync_host("a", true).await;
    let (host_b, access_b, tx_b, mach_b, _db) = setup_sync_host("b", true).await;
    let (host_c, access_c, tx_c, mach_c, _dc) = setup_sync_host("c", true).await;

    access_b.set_members(BTreeSet::from(["pen-a".to_owned(), "pen-c".to_owned()]));
    access_c.set_members(BTreeSet::from(["pen-a".to_owned(), "pen-b".to_owned()]));
    let _ = access_a;

    // Host A writes a synced page, a thread-private page, and a local-* project page.
    host_a
        .command(ClientFrame::MemoryWriteFile {
            machine: None,
            req_id: "a1".into(),
            client_request_id: "a1".into(),
            path: "concepts/shared.md".into(),
            content: "# Shared\n\nWritten on A.\n".into(),
            base_revision: None,
            allow_shrink: None,
        })
        .await
        .unwrap();
    host_a
        .command(ClientFrame::MemoryWriteFile {
            machine: None,
            req_id: "a2".into(),
            client_request_id: "a2".into(),
            path: "threads/private-thread-1.md".into(),
            content: "Private thread note on A.\n".into(),
            base_revision: None,
            allow_shrink: None,
        })
        .await
        .unwrap();
    host_a
        .command(ClientFrame::MemoryWriteFile {
            machine: None,
            req_id: "a3".into(),
            client_request_id: "a3".into(),
            path: "projects/local-scratch.md".into(),
            content: "Local scratch project on A.\n".into(),
            base_revision: None,
            allow_shrink: None,
        })
        .await
        .unwrap();
    // Remember into a `local-*` project must NOT leak via synced episodic shards either!
    host_a
        .memory()
        .remember(goat2_memory::RememberRequest {
            taxonomy: None,
            scope: goat2_contracts::MemoryScope::Project,
            text: "LOCAL_ONLY_PROJECT_SECRET_NEVER_SYNC".into(),
            memory_id: None,
            project_key: Some("local-private-repo".into()),
            thread_id: None,
            source_id: None,
            actor: "test".into(),
            provenance: None,
        })
        .await
        .unwrap();
    // Forgetting a thread-private file must NOT leak its path or sentence to peers!
    host_a
        .command(ClientFrame::MemoryForget {
            machine: None,
            req_id: "a4".into(),
            client_request_id: "a4".into(),
            memory_id: None,
            sentence: None,
            source_id: None,
            path: Some("threads/private-thread-1.md".into()),
        })
        .await
        .unwrap();

    // Host C writes a concurrent conflicting version of `concepts/shared.md` and another page.
    host_c
        .command(ClientFrame::MemoryWriteFile {
            machine: None,
            req_id: "c1".into(),
            client_request_id: "c1".into(),
            path: "concepts/shared.md".into(),
            content: "# Shared\n\nWritten concurrently on C.\n".into(),
            base_revision: None,
            allow_shrink: None,
        })
        .await
        .unwrap();
    host_c
        .command(ClientFrame::MemoryWriteFile {
            machine: None,
            req_id: "c2".into(),
            client_request_id: "c2".into(),
            path: "people/jun.md".into(),
            content: "# Jun\n\nOwner of GOAT 2.\n".into(),
            base_revision: None,
            allow_shrink: None,
        })
        .await
        .unwrap();

    // Sync rounds: A <-> B, then B <-> C (store-and-forward relay!), then A <-> B again.
    let ws_ab1 = dial_memory_stream(&tx_b, "pen-a", "Host A").await.unwrap();
    assert_eq!(
        run_client_sync_round(ws_ab1, host_a.memory(), "pen-b", &mach_b.node_id, "Host B").await,
        PeerSyncOutcome::Synced
    );

    let ws_bc1 = dial_memory_stream(&tx_c, "pen-b", "Host B").await.unwrap();
    assert_eq!(
        run_client_sync_round(ws_bc1, host_b.memory(), "pen-c", &mach_c.node_id, "Host C").await,
        PeerSyncOutcome::Synced
    );

    let ws_ab2 = dial_memory_stream(&tx_b, "pen-a", "Host A").await.unwrap();
    assert_eq!(
        run_client_sync_round(ws_ab2, host_a.memory(), "pen-b", &mach_b.node_id, "Host B").await,
        PeerSyncOutcome::Synced
    );

    // All three hosts must converge identically on `concepts/shared.md` AND `people/jun.md`!
    let doc_a = host_a
        .memory()
        .read_file("concepts/shared.md".into(), false)
        .await
        .unwrap();
    let doc_b = host_b
        .memory()
        .read_file("concepts/shared.md".into(), false)
        .await
        .unwrap();
    let doc_c = host_c
        .memory()
        .read_file("concepts/shared.md".into(), false)
        .await
        .unwrap();
    assert_eq!(doc_a.content, doc_b.content);
    assert_eq!(doc_b.content, doc_c.content);
    assert_eq!(doc_a.revision, doc_c.revision);
    assert!(
        !doc_a.conflicts.is_empty()
            && doc_a.conflicts == doc_b.conflicts
            && doc_b.conflicts == doc_c.conflicts,
        "deterministic conflict loser must exist identically on A, B, C: a={:?} b={:?} c={:?}",
        doc_a.conflicts,
        doc_b.conflicts,
        doc_c.conflicts
    );

    // Host A received `people/jun.md` relayed through Host B!
    let jun_a = host_a
        .memory()
        .read_file("people/jun.md".into(), false)
        .await
        .unwrap();
    assert!(jun_a.content.contains("Owner of GOAT 2"));

    // Host B and Host C must NEVER have received Host A's thread-private or local-* project files.
    assert!(
        host_b
            .memory()
            .read_file("threads/private-thread-1.md".into(), false)
            .await
            .is_err()
    );
    assert!(
        host_b
            .memory()
            .read_file("projects/local-scratch.md".into(), false)
            .await
            .is_err()
    );
    assert!(
        host_c
            .memory()
            .read_file("threads/private-thread-1.md".into(), false)
            .await
            .is_err()
    );
    // Neither Host B nor Host C may have received the local-* project memory via episodic shards!
    let search_b = host_b
        .memory()
        .search(goat2_memory::SearchRequest {
            query: "LOCAL_ONLY_PROJECT_SECRET_NEVER_SYNC".into(),
            scope: None,
            project_key: None,
            thread_id: None,
            limit: Some(10),
            time_budget_ms: None,
            byte_budget: None,
        })
        .await
        .unwrap();
    assert!(
        search_b.hits.is_empty(),
        "local-* project remember must never leak to peer via episodic shard: {search_b:?}"
    );
}

/// Answers every memory request of this host with a fixed response, or closes it without one, and counts them.
struct RefusingPeers {
    answers: HashMap<&'static str, Option<&'static str>>,
    dials: Mutex<HashMap<String, usize>>,
}

impl PeerTransport for RefusingPeers {
    fn open(&self, target: ServiceTarget) -> TransportFuture {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let (client, mut server) = tokio::io::duplex(4096);
        let answer = self.answers[target.node_id.as_str()];
        *self
            .dials
            .lock()
            .unwrap()
            .entry(target.node_id)
            .or_default() += 1;
        tokio::spawn(async move {
            let _ = server.read(&mut [0u8; 1024]).await;
            if let Some(answer) = answer {
                let _ = server.write_all(answer.as_bytes()).await;
                let _ = server.shutdown().await;
            }
        });
        Box::pin(async move { Ok(peer_io(Vec::new(), client)) })
    }
}

/// This host waits before it dials a machine that refused or failed. Only a memory session that machine may open ends
/// that wait: a revoked machine, one with a narrower role and a stranger are refused by the real route and change
/// nothing.
#[tokio::test]
async fn only_an_authorized_machine_s_session_ends_our_wait_for_it() {
    const WAITING: &str = "cccccccccccccccccccccccccc";
    /// A person syncs this one to run a round and see it finish.
    const MARKER: &str = "dddddddddddddddddddddddddd";
    const DISABLED: &str = "HTTP/1.1 403 Forbidden\r\nx-goat2-memory-sync-reason: disabled\r\ncontent-length: 0\r\n\r\n";

    let (host, inbound, tx, _machine, _dir) = setup_sync_host("gate", true).await;
    // An ordinary wait is 5 s here, so the clock stands still while the host works.
    tokio::time::pause();
    for answer in [Some(DISABLED), None] {
        let peers = Arc::new(RefusingPeers {
            answers: HashMap::from([(WAITING, answer), (MARKER, Some(DISABLED))]),
            dials: Mutex::default(),
        });
        let bindings = Arc::new(Bindings::in_memory());
        // Its own table, so what the route refuses below is still a machine we may dial.
        let outbound = PeerAccess::new("pen-self-gate");
        outbound.set_members(BTreeSet::from([WAITING.to_owned(), MARKER.to_owned()]));
        let mut members = Vec::new();
        for node in [WAITING, MARKER] {
            let device = format!("{node}-device");
            bindings
                .check_and_bind(&device, node, "2026-12-01T00:00:00Z")
                .unwrap();
            members.push(SnapshotMember {
                node_id: node.into(),
                noise_pub: "x".into(),
                name: node.into(),
                online: true,
            });
        }
        let links = PenLinks::with_transport(
            peers.clone(),
            "pen-self-gate".into(),
            RemoteLinks::new(),
            bindings,
            Arc::default(),
            None,
        );
        links.set_peer_access(outbound);
        links.sync(&members);
        *host.pen_links_slot().lock().unwrap() = Some(links.clone());

        let dials = |node: &str| peers.dials.lock().unwrap().get(node).copied().unwrap_or(0);
        // A local write asks for a round with everyone. The second request is only answered after that round.
        let round = async |n: usize| {
            let page = format!("concepts/gate-{n}.md");
            let text = format!("# Gate {n} {}\n", answer.is_some());
            goat2_host::memory::commands::write_file(host.memory(), page, text, None, None)
                .await
                .unwrap();
            for _ in 0..2 {
                let seen = dials(MARKER);
                let marker = Some(format!("{MARKER}-device"));
                goat2_host::memory::commands::sync_now(host.memory(), marker)
                    .await
                    .unwrap();
                let answered = async {
                    while dials(MARKER) == seen {
                        // discipline-allow: test-fixed-sleep paused virtual clock, polling with a deadline
                        tokio::time::sleep(Duration::from_millis(1)).await;
                    }
                };
                tokio::time::timeout(Duration::from_secs(4), answered)
                    .await
                    .expect("a round ran");
            }
        };
        let start = tokio::time::Instant::now();
        round(0).await;
        assert_eq!(dials(WAITING), 1);

        inbound.set_members(BTreeSet::new());
        for refused in ["a stranger", "revoked", "a worker"] {
            match refused {
                "revoked" => {
                    inbound.set_members(BTreeSet::from([WAITING.to_owned()]));
                    inbound.revoke_member(WAITING);
                }
                "a worker" => {
                    inbound.clear_revocation(WAITING);
                    inbound.set_member_role(WAITING, PeerRole::Worker);
                }
                _ => {}
            }
            let answer = dial_memory_stream(&tx, WAITING, "Waiting").await;
            assert!(answer.is_err(), "{refused}");
            round(1).await;
            assert_eq!(dials(WAITING), 1, "{refused} ended the wait");
        }
        inbound.set_member_role(WAITING, PeerRole::Peer);
        let mut session = dial_memory_stream(&tx, WAITING, "Waiting").await.unwrap();
        let hello = futures_util::StreamExt::next(&mut session).await;
        assert!(hello.is_some_and(|m| m.is_ok()), "the session is served");
        round(2).await;
        assert_eq!(dials(WAITING), 2, "its own session ends the wait");
        assert!(start.elapsed() < Duration::from_secs(5), "no wait ran out");
        links.stop();
    }
}
