//! Integration tests for the host-embedded `goat2-control` Raft control plane and its Pen 2
//! `goat2-raft` (`goat2.raft`) transport wiring.

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::sync::{Arc, RwLock};
use std::time::Duration;

use goat2_host::config::{EngineChoice, HostConfig};
use goat2_host::control_plane::{
    BoxedRaftStream, Command, ControlPlaneConfig, ControlPlaneError, ControlPlaneHandle,
    ControlPlaneState, ControlTimings, NodeId, PeerEndpoint, RaftDialFuture, RaftDialer,
    RaftRequest, RaftResponse, Response,
};
use goat2_host::ws::peer::{PeerAccess, PeerCapability};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

/// Encodes one length-prefixed JSON `goat2-raft` wire frame carrying a `PreVote` RPC whose
/// claimed candidate is `sender_node_id`.
fn encode_prevote_frame(frame_id: u64, sender_node_id: NodeId) -> Vec<u8> {
    let req_val = serde_json::json!({
        "lineage": { "n": 1, "id": "" },
        "rpc": {
            "type": "preVote",
            "body": {
                "vote": {
                    "leader_id": { "term": 1, "node_id": sender_node_id },
                    "committed": false
                },
                "last_log_id": null,
                "leadership_transfer_from": null
            }
        }
    });
    let req: RaftRequest = serde_json::from_value(req_val).expect("valid RaftRequest");
    assert_eq!(req.sender(), sender_node_id);
    let body = serde_json::to_vec(&serde_json::json!({
        "id": frame_id,
        "req": req,
    }))
    .unwrap();
    let mut wire = (body.len() as u32).to_be_bytes().to_vec();
    wire.extend_from_slice(&body);
    wire
}

/// Reads one length-prefixed JSON `goat2-raft` response frame from `stream`.
async fn read_response_frame<S: tokio::io::AsyncRead + Unpin>(
    stream: &mut S,
) -> (u64, RaftResponse) {
    let len = tokio::time::timeout(Duration::from_secs(5), stream.read_u32())
        .await
        .expect("response length timeout")
        .expect("response length read") as usize;
    let mut body = vec![0u8; len];
    tokio::time::timeout(Duration::from_secs(5), stream.read_exact(&mut body))
        .await
        .expect("response body timeout")
        .expect("response body read");
    let frame: serde_json::Value = serde_json::from_slice(&body).unwrap();
    let id = frame["id"].as_u64().expect("frame id");
    let res: RaftResponse =
        serde_json::from_value(frame["res"].clone()).expect("valid RaftResponse");
    (id, res)
}

/// In-process duplex router exercising the full `goat2-raft` wire framing (`StreamTransport`,
/// `Prefixed`, `serve_line`, and `ControlPlaneHandle::serve_verified_stream` sender checks).
#[derive(Default)]
struct InProcessRaftRouter {
    nodes: RwLock<BTreeMap<NodeId, Arc<ControlPlaneHandle>>>,
}

impl InProcessRaftRouter {
    fn register(&self, id: NodeId, handle: Arc<ControlPlaneHandle>) {
        self.nodes
            .write()
            .unwrap_or_else(|p| p.into_inner())
            .insert(id, handle);
    }
}

struct NodeRaftDialer {
    caller_pen_node_id: String,
    router: Arc<InProcessRaftRouter>,
}

impl RaftDialer for NodeRaftDialer {
    fn dial(&self, target: NodeId, _addr: &str) -> RaftDialFuture {
        let target_cp = self
            .router
            .nodes
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .get(&target)
            .cloned();
        let caller_pen_node_id = self.caller_pen_node_id.clone();
        Box::pin(async move {
            let Some(target_cp) = target_cp else {
                return Err(io::Error::new(
                    io::ErrorKind::ConnectionRefused,
                    format!("raft node {target} not registered"),
                ));
            };
            let (client_half, server_half) = tokio::io::duplex(256 * 1024);
            let prefixed = goat2_control::wire::Prefixed::new(Vec::new(), server_half);
            tokio::spawn(async move {
                target_cp
                    .serve_verified_stream(caller_pen_node_id, prefixed, std::future::pending())
                    .await;
            });
            Ok(Box::pin(client_half) as BoxedRaftStream)
        })
    }
}

#[tokio::test]
async fn single_node_standalone_bootstrap_propose_health_and_graceful_shutdown() {
    let dir = tempfile::tempdir().unwrap();
    let cp = ControlPlaneHandle::start(ControlPlaneConfig::standalone(
        dir.path().to_path_buf(),
        "machine-standalone".into(),
    ))
    .await
    .unwrap();

    let leader = cp.wait_for_leader(Duration::from_secs(10)).await.unwrap();
    assert_eq!(leader, 1);

    let health = cp.health_snapshot().await;
    assert_eq!(health.state, ControlPlaneState::Active);
    assert!(health.is_leader);
    assert!(health.term.unwrap_or(0) >= 1);
    assert_eq!(health.voters, 1);
    assert_eq!(health.leader_node_id, Some(1));
    assert!(health.control_status.is_some());

    let (_, home_res) = cp
        .propose(Command::SetHome {
            machine: "machine-standalone".into(),
        })
        .await
        .unwrap();
    assert_eq!(home_res, Response::HomeSet);

    let (idx, lease_res) = cp
        .propose(Command::LeaseAcquire {
            key: "bot:alpha".into(),
            holder: "machine-standalone".into(),
            ttl_ms: 60_000,
        })
        .await
        .unwrap();
    let fence = match lease_res {
        Response::LeaseGranted {
            fence,
            expires_at_ms,
        } => {
            assert_eq!(fence, idx);
            assert!(expires_at_ms > 0);
            fence
        }
        other => panic!("expected LeaseGranted, got {other:?}"),
    };

    let (home, lease) = cp
        .node()
        .expect("active node")
        .read(|s| (s.home.clone(), s.leases.get("bot:alpha").cloned()))
        .await;
    assert_eq!(home.as_deref(), Some("machine-standalone"));
    let lease = lease.expect("persisted lease");
    assert_eq!(lease.holder, "machine-standalone");
    assert_eq!(lease.fence, fence);

    cp.shutdown().await;
    assert_eq!(cp.state(), ControlPlaneState::Stopped);
    assert!(!cp.is_active());
    assert!(matches!(
        cp.propose(Command::SetHome {
            machine: "machine-standalone".into(),
        })
        .await,
        Err(ControlPlaneError::Inactive(_))
    ));

    // Re-open on the same TempDir and verify the Raft log and applied state survive restart.
    let reopened = ControlPlaneHandle::start(ControlPlaneConfig::standalone(
        dir.path().to_path_buf(),
        "machine-standalone".into(),
    ))
    .await
    .unwrap();
    let leader = reopened
        .wait_for_leader(Duration::from_secs(10))
        .await
        .unwrap();
    assert_eq!(leader, 1);

    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let (home, lease) = reopened
            .node()
            .expect("reopened node")
            .read(|s| (s.home.clone(), s.leases.get("bot:alpha").cloned()))
            .await;
        if home.as_deref() == Some("machine-standalone")
            && lease.as_ref().is_some_and(|l| l.fence == fence)
        {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "persisted state did not replay after restart: home={home:?}, lease={lease:?}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    reopened.shutdown().await;
}

#[tokio::test]
async fn three_node_cluster_formation_over_raft_transport_and_failover_health() {
    let dir1 = tempfile::tempdir().unwrap();
    let dir2 = tempfile::tempdir().unwrap();
    let dir3 = tempfile::tempdir().unwrap();

    let cluster_id = "cluster-3node-test";
    let router = Arc::new(InProcessRaftRouter::default());

    let node1 = ControlPlaneHandle::start_with_dialer(
        ControlPlaneConfig::cluster_member(
            dir1.path().to_path_buf(),
            "machine-1".into(),
            1,
            cluster_id,
            true,
        ),
        Arc::new(NodeRaftDialer {
            caller_pen_node_id: "pen-node-1".into(),
            router: router.clone(),
        }),
    )
    .await
    .unwrap();

    let node2 = ControlPlaneHandle::start_with_dialer(
        ControlPlaneConfig::cluster_member(
            dir2.path().to_path_buf(),
            "machine-2".into(),
            2,
            cluster_id,
            false,
        ),
        Arc::new(NodeRaftDialer {
            caller_pen_node_id: "pen-node-2".into(),
            router: router.clone(),
        }),
    )
    .await
    .unwrap();

    let node3 = ControlPlaneHandle::start_with_dialer(
        ControlPlaneConfig::cluster_member(
            dir3.path().to_path_buf(),
            "machine-3".into(),
            3,
            cluster_id,
            false,
        ),
        Arc::new(NodeRaftDialer {
            caller_pen_node_id: "pen-node-3".into(),
            router: router.clone(),
        }),
    )
    .await
    .unwrap();

    router.register(1, node1.clone());
    router.register(2, node2.clone());
    router.register(3, node3.clone());

    let endpoints = [
        PeerEndpoint {
            node_id: 1,
            machine_id: "machine-1".into(),
            pen_node_id: "pen-node-1".into(),
            noise_pub: None,
        },
        PeerEndpoint {
            node_id: 2,
            machine_id: "machine-2".into(),
            pen_node_id: "pen-node-2".into(),
            noise_pub: None,
        },
        PeerEndpoint {
            node_id: 3,
            machine_id: "machine-3".into(),
            pen_node_id: "pen-node-3".into(),
            noise_pub: None,
        },
    ];
    for handle in [&node1, &node2, &node3] {
        for ep in &endpoints {
            handle.peers().upsert_peer(ep.clone());
        }
    }

    assert_eq!(
        node1
            .wait_for_leader(Duration::from_secs(10))
            .await
            .unwrap(),
        1
    );

    node1.add_learner(2, "machine-2").await.unwrap();
    node1.add_learner(3, "machine-3").await.unwrap();
    node1
        .set_voters(BTreeSet::from([1u64, 2u64, 3u64]))
        .await
        .unwrap();

    let (_, home_res) = node1
        .propose(Command::SetHome {
            machine: "machine-1".into(),
        })
        .await
        .unwrap();
    assert_eq!(home_res, Response::HomeSet);

    let (_, lease_res) = node1
        .propose(Command::LeaseAcquire {
            key: "bot:cluster".into(),
            holder: "machine-1".into(),
            ttl_ms: 60_000,
        })
        .await
        .unwrap();
    let expected_fence = match lease_res {
        Response::LeaseGranted { fence, .. } => fence,
        other => panic!("expected LeaseGranted, got {other:?}"),
    };

    // Wait for all 3 replicas to apply the replicated state.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    for (id, handle) in [(1u64, &node1), (2, &node2), (3, &node3)] {
        loop {
            let applied = handle
                .node()
                .expect("active node")
                .read(|s| {
                    s.home.as_deref() == Some("machine-1")
                        && s.leases
                            .get("bot:cluster")
                            .is_some_and(|l| l.holder == "machine-1" && l.fence == expected_fence)
                })
                .await;
            if applied {
                break;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "node {id} did not converge on replicated lease"
            );
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    }

    let h1 = node1.health_snapshot().await;
    assert_eq!(h1.state, ControlPlaneState::Active);
    assert!(h1.is_leader);
    assert_eq!(h1.voters, 3);
    assert!(h1.term.unwrap_or(0) >= 1);
    assert_eq!(h1.leader_node_id, Some(1));

    let h2 = node2.health_snapshot().await;
    assert_eq!(h2.state, ControlPlaneState::Active);
    assert_eq!(h2.voters, 3);
    assert_eq!(h2.leader_node_id, Some(1));

    let h3 = node3.health_snapshot().await;
    assert_eq!(h3.state, ControlPlaneState::Active);
    assert_eq!(h3.voters, 3);
    assert_eq!(h3.leader_node_id, Some(1));

    // Failover: shut down leader node 1 and verify one of the two remaining voters takes over
    // and commits a new proposal under a higher term.
    node1.shutdown().await;

    let failover_deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    let new_leader = loop {
        let mut elected = None;
        for (id, handle) in [(2u64, &node2), (3u64, &node3)] {
            let h = handle.health_snapshot().await;
            if h.is_leader && h.leader_node_id == Some(id) && h.term > h1.term {
                elected = Some(handle.clone());
                break;
            }
        }
        if let Some(leader) = elected {
            break leader;
        }
        assert!(
            tokio::time::Instant::now() < failover_deadline,
            "remaining voters did not elect a new leader after node 1 shutdown"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    };

    let (_, post_failover) = new_leader
        .propose(Command::LeaseAcquire {
            key: "bot:after-failover".into(),
            holder: "machine-failover".into(),
            ttl_ms: 60_000,
        })
        .await
        .unwrap();
    assert!(matches!(post_failover, Response::LeaseGranted { .. }));

    node2.shutdown().await;
    node3.shutdown().await;
}

#[tokio::test]
async fn sender_spoofing_and_member_revocation_close_raft_stream() {
    let dir = tempfile::tempdir().unwrap();
    let cp = ControlPlaneHandle::start(ControlPlaneConfig::standalone(
        dir.path().to_path_buf(),
        "machine-1".into(),
    ))
    .await
    .unwrap();
    cp.wait_for_leader(Duration::from_secs(10)).await.unwrap();

    cp.peers().upsert_peer(PeerEndpoint {
        node_id: 2,
        machine_id: "machine-2".into(),
        pen_node_id: "pen-peer-2".into(),
        noise_pub: None,
    });

    // 1. Sender spoofing: verified Pen peer 2 sends a RaftRequest claiming sender() == 3.
    //    `serve_verified_stream` must drop the stream immediately with zero reply bytes.
    let (mut client, server) = tokio::io::duplex(64 * 1024);
    let cp_clone = cp.clone();
    let server_task = tokio::spawn(async move {
        cp_clone
            .serve_verified_stream("pen-peer-2".into(), server, std::future::pending())
            .await;
    });

    let spoofed = encode_prevote_frame(1, 3);
    client.write_all(&spoofed).await.unwrap();
    client.flush().await.unwrap();

    let mut reply_buf = Vec::new();
    let n = tokio::time::timeout(Duration::from_secs(5), client.read_to_end(&mut reply_buf))
        .await
        .expect("spoofed stream should close promptly")
        .expect("read_to_end");
    assert_eq!(n, 0, "spoofed request must receive no reply bytes");
    tokio::time::timeout(Duration::from_secs(5), server_task)
        .await
        .expect("server task exits after spoofing")
        .expect("join");

    // 2. Member revocation: an active `goat2-raft` stream closes immediately when the peer leaves
    //    the mesh (loses `PeerCapability::ControlRaft`).
    let access = PeerAccess::new("pen-self-1");
    access.set_members(
        ["pen-self-1".to_owned(), "pen-peer-2".to_owned()]
            .into_iter()
            .collect(),
    );
    let (mut client, server) = tokio::io::duplex(64 * 1024);
    let cp_clone = cp.clone();
    let access_clone = access.clone();
    let server_task = tokio::spawn(async move {
        let revoked = async move {
            access_clone
                .wait_revoked("pen-peer-2", PeerCapability::ControlRaft)
                .await;
        };
        cp_clone
            .serve_verified_stream("pen-peer-2".into(), server, revoked)
            .await;
    });

    // Prove the stream is active and answers a legitimate request from sender 2 first.
    let valid = encode_prevote_frame(7, 2);
    client.write_all(&valid).await.unwrap();
    client.flush().await.unwrap();
    let (reply_id, reply) = read_response_frame(&mut client).await;
    assert_eq!(reply_id, 7);
    assert!(matches!(reply, RaftResponse::Reply(_)));

    // Revoke peer 2 from the mesh.
    access.set_members(["pen-self-1".to_owned()].into_iter().collect());

    tokio::time::timeout(Duration::from_secs(5), server_task)
        .await
        .expect("revoked stream task should exit promptly")
        .expect("join");
    let mut eof_buf = [0u8; 16];
    let n = tokio::time::timeout(Duration::from_secs(5), client.read(&mut eof_buf))
        .await
        .expect("client should observe EOF promptly")
        .expect("read");
    assert_eq!(n, 0, "revoked stream must close cleanly with EOF");

    cp.shutdown().await;
}

#[tokio::test]
async fn fake_host_does_not_implicitly_start_a_control_plane() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = HostConfig {
        data_dir: dir.path().to_path_buf(),
        port: 0,
        ui_token: Some("test-ui-token".into()),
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

    let running = goat2_host::server::start(cfg).await.unwrap();
    let port = running.ready.port;

    let response = reqwest::Client::new()
        .get(format!("http://127.0.0.1:{port}/health"))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status().as_u16(), 200);
    let body: serde_json::Value = response.json().await.unwrap();
    assert_eq!(body["ok"], true);
    if std::env::var_os(goat2_host::control_plane::CONTROL_PLANE_ENV).is_none() {
        assert_eq!(body["controlPlane"]["state"], "disabled");
        // A fake engine must not implicitly create any Raft files.
        assert!(
            !dir.path().join("control").exists(),
            "fake host must not create control/"
        );
    }

    running.shutdown().await;
}

#[tokio::test]
async fn corrupt_control_plane_degrades_to_failed_without_blocking_host_startup() {
    let dir = tempfile::tempdir().unwrap();
    let control_dir = dir.path().join("control");
    std::fs::create_dir_all(&control_dir).unwrap();
    // Corrupt cluster.json triggers a startup parse error when resuming the control plane.
    std::fs::write(control_dir.join("cluster.json"), b"{not valid json").unwrap();

    let cfg = HostConfig {
        data_dir: dir.path().to_path_buf(),
        port: 0,
        ui_token: Some("test-ui-token".into()),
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

    let running = goat2_host::server::start(cfg)
        .await
        .expect("corrupt control/cluster.json must not prevent host startup");
    let port = running.ready.port;

    let body: serde_json::Value = reqwest::Client::new()
        .get(format!("http://127.0.0.1:{port}/health"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(body["ok"], true);
    assert_eq!(body["controlPlane"]["state"], "failed");
    assert!(
        body["controlPlane"]["error"]
            .as_str()
            .is_some_and(|s| !s.is_empty()),
        "failed controlPlane health must include error detail: {body}"
    );
    assert!(!running.host.control_plane().is_active());

    running.shutdown().await;
}

#[derive(Clone, Default)]
struct Captured(Arc<std::sync::Mutex<Vec<u8>>>);

impl io::Write for Captured {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// openraft warns for every failed heartbeat and replication call. With the host's own subscriber
/// and its default filter, a machine that is off for a minute gives one line on stderr and one in
/// host.jsonl. The clock is paused, and this thread runs everything the test logs.
#[tokio::test(start_paused = true)]
async fn a_machine_off_for_a_minute_gives_one_line_in_each_log() {
    let dir = tempfile::tempdir().unwrap();
    let mut config = ControlPlaneConfig::cluster_member(
        dir.path().to_path_buf(),
        "m1".into(),
        1,
        "cluster-log",
        true,
    );
    config.timings = ControlTimings::relay();
    let dialer = Arc::new(NodeRaftDialer {
        caller_pen_node_id: "aaaaaaaaaaaaaaaaaaaaaaaaaa".into(),
        router: Arc::default(),
    });
    let cp = ControlPlaneHandle::start_with_dialer(config, dialer)
        .await
        .unwrap();
    cp.wait_for_leader(Duration::from_secs(60)).await.unwrap();

    let host_log = goat2_host::diagnostics::HostLogWriter::open(dir.path()).unwrap();
    let written = Captured::default();
    let stderr = written.clone();
    let _logging = tracing::subscriber::set_default(goat2_host::logging::subscriber_with_host_log(
        tracing_subscriber::EnvFilter::new("warn"),
        move || stderr.clone(),
        false,
        Some(host_log.clone()),
    ));
    let joining = cp.clone();
    let join = tokio::spawn(async move { joining.add_learner(2, "m2").await });
    // discipline-allow: test-fixed-sleep paused clock, no real time passes
    tokio::time::sleep(Duration::from_secs(60)).await;
    let text = String::from_utf8(written.0.lock().unwrap().clone()).unwrap();
    let lines: Vec<_> = text.lines().collect();
    println!("LOG_LINES_IN_A_MINUTE {}", lines.len());
    let entries = host_log.recent(1_000, None, None);
    cp.shutdown().await;
    let _ = join.await;
    assert_eq!(lines.len(), 1, "{text}");
    assert!(text.contains("control peer unreachable"), "{text}");
    assert_eq!(entries.len(), 1, "{entries:?}");
}
