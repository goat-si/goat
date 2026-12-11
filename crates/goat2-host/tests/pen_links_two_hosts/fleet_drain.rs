//! #4438: fleet-wide machine drain over Pen 2 and hidden machines.
//!
//! Hub A (the fixture's local host) and hub C both link to peer B (the fixture's remote host, served by the real
//! peer router). A drains or cordons B through `PeerRpcBody::MachineDrain`; B changes its own drain registry and
//! reports it in `PeerHostStatus.drainState`, so C, which never called anything, excludes B from placement. An
//! older B (no `fleet.machine_drain/1`) or an unreachable B leaves only A's outbound exclusion. Uncordon reverses
//! every path. A hidden machine leaves `host.status`, placement and the `thread.list` fan-out on that hub only.

use super::*;
use goat2_host_mcp_dispatch::HostMcp as _;

use async_trait::async_trait;
use goat2_contracts::{HostFrame, MeshHello};
use goat2_fleet::admission::DrainState;
use goat2_host::control::machine::{
    drain_registry_for_host, machine_drain_state, set_machine_drain, set_machine_hidden,
};
use goat2_host::mcp::remote_dispatch::{OpenedPeerStream, all_hosts_peers};
use goat2_host_peer::rpc::MachineDrainAction;

const HUB_C_PEN_NODE: &str = "cccccccccccccccccccccccccc";
const HUB_C_DEVICE_ID: &str = "hub-c-dev-03";

struct HubC {
    _dir: tempfile::TempDir,
    host: Host,
    links: Arc<PenLinks>,
    remote_links: Arc<RemoteLinks>,
}

impl Drop for HubC {
    fn drop(&mut self) {
        self.remote_links.stop_all();
    }
}

/// B reports its own registry on `/mesh/host_status`, as the production server binds it.
fn bind_remote_drain_registry(fx: &TwoHostFixture) {
    fx.remote_access.bind_drain_registry(
        drain_registry_for_host(&fx._remote),
        REMOTE_DEVICE_ID.into(),
    );
}

/// A second hub linked to the fixture's remote peer B through its own Pen loopback.
async fn attach_hub_c(fx: &TwoHostFixture) -> HubC {
    let (dir, host) = open_host_with_id(HUB_C_DEVICE_ID, "Hub C");
    fx.remote_access.set_members(BTreeSet::from([
        LOCAL_PEN_NODE.to_owned(),
        REMOTE_PEN_NODE.to_owned(),
        HUB_C_PEN_NODE.to_owned(),
    ]));
    let transport = Arc::new(LoopbackPeerTransport {
        target_node: REMOTE_PEN_NODE.to_owned(),
        caller_node: HUB_C_PEN_NODE.to_owned(),
        caller_name: "Hub C".to_owned(),
        streams: fx.peer_tx.clone(),
        access: fx.remote_access.clone(),
        online: Arc::new(AtomicBool::new(true)),
        opens: Arc::new(AtomicUsize::new(0)),
    });
    let remote_links = RemoteLinks::new();
    let _ = host.set_remote_links(remote_links.clone());
    let bindings = Arc::new(Bindings::in_memory());
    let sched = host.scheduler().clone();
    let links = PenLinks::with_transport_and_config(
        transport,
        HUB_C_PEN_NODE.to_owned(),
        remote_links.clone(),
        bindings.clone(),
        host.identity_alerts().clone(),
        Some(Arc::new(move || sched.touch())),
        PenLinksConfig {
            max_work_links: 0,
            ..PenLinksConfig::default()
        },
    );
    *host.pen_links_slot().lock().unwrap() = Some(links.clone());
    links.sync(&[
        member(HUB_C_PEN_NODE, "Hub C", true),
        member(REMOTE_PEN_NODE, "Remote Box", true),
    ]);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while bindings.node_of(REMOTE_DEVICE_ID).is_none() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "hub C did not bind the remote in time"
        );
        // discipline-allow: test-fixed-sleep bounded poll (5 s) until hub C binds the remote; no deadline is armed on it
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    HubC {
        _dir: dir,
        host,
        links,
        remote_links,
    }
}

fn ok(res: SurfaceResult) -> Value {
    match res {
        SurfaceResult::Ok { value, .. } => value,
        other => panic!("expected ok, got {other:?}"),
    }
}

/// `host.status` with placement on `hub`: B's entry and B's placement row.
async fn remote_row_and_placement(hub: &Host) -> (Value, Value) {
    let value = ok(host_status::execute(
        hub,
        HostStatusArgs {
            placement: Some(HostStatusPlacementArgs::default()),
            ..Default::default()
        },
    )
    .await);
    let row = value["hosts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|h| h["host"] == REMOTE_DEVICE_ID)
        .cloned()
        .unwrap_or_else(|| panic!("no remote row: {value}"));
    let placement = value["placement"].clone();
    (row, placement)
}

fn eligible_hosts(placement: &Value) -> Vec<String> {
    placement["eligible"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|e| e["host"].as_str().map(str::to_owned))
        .collect()
}

fn skipped_reasons(placement: &Value, host: &str) -> Vec<String> {
    placement["skipped"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["host"] == host)
        .map(|s| {
            s["reasons"]
                .as_array()
                .unwrap()
                .iter()
                .map(|r| r.as_str().unwrap().to_owned())
                .collect()
        })
        .unwrap_or_default()
}

#[tokio::test]
async fn hub_a_drains_peer_b_and_hub_c_excludes_it_then_uncordon_restores_every_hub() {
    let fx = setup_two_hosts().await;
    bind_remote_drain_registry(&fx);
    let hub_c = attach_hub_c(&fx).await;

    // Before: hub C places on B.
    let (row, placement) = remote_row_and_placement(&hub_c.host).await;
    assert_eq!(row["drainState"], "active", "{row}");
    assert!(
        eligible_hosts(&placement).contains(&REMOTE_DEVICE_ID.to_owned()),
        "{placement}"
    );

    // Hub A drains B fleet-wide: B changes its own state (its seeded run keeps it draining).
    let drained =
        ok(set_machine_drain(&fx.local, REMOTE_DEVICE_ID, MachineDrainAction::Drain).await);
    assert_eq!(drained["scope"], "fleet", "{drained}");
    assert_eq!(drained["fleetWide"], true, "{drained}");
    assert_eq!(drained["drainState"], "draining", "{drained}");
    assert_eq!(drained["acceptingPlacements"], false, "{drained}");
    assert_eq!(
        drained["activeRuns"], 1,
        "B counts its own running run: {drained}"
    );
    assert_eq!(
        drain_registry_for_host(&fx._remote).state(REMOTE_DEVICE_ID),
        DrainState::Draining,
        "B's own registry holds the drain"
    );
    assert!(
        drain_registry_for_host(&fx.local).snapshot().is_empty(),
        "hub A keeps no outbound entry: B is authoritative"
    );
    assert_eq!(
        machine_drain_state(&fx.local, REMOTE_DEVICE_ID),
        DrainState::Draining
    );

    // Hub A reads B's status too, so it caches B as draining.
    let (row, _) = remote_row_and_placement(&fx.local).await;
    assert_eq!(row["drainState"], "draining", "{row}");

    // Hub C, which called nothing, sees B draining on its next status read and stops placing there.
    let (row, placement) = remote_row_and_placement(&hub_c.host).await;
    assert_eq!(row["drainState"], "draining", "{row}");
    assert!(
        !eligible_hosts(&placement).contains(&REMOTE_DEVICE_ID.to_owned()),
        "{placement}"
    );
    assert!(
        skipped_reasons(&placement, REMOTE_DEVICE_ID).contains(&"draining".to_owned()),
        "{placement}"
    );
    assert_eq!(
        machine_drain_state(&hub_c.host, REMOTE_DEVICE_ID),
        DrainState::Draining
    );
    // machine.placement on hub C reads no caller state; any caller will do.
    let caller = goat2_host::api::Caller {
        thread_id: ThreadId::from("placement-reader"),
        run_id: "run-placement".into(),
        process_generation: 0,
        kind: ThreadKind::User,
    };
    let ranked = ok(goat2_host::api::McpHost::machine_placement(
        hub_c.host.mcp(),
        &caller,
        Default::default(),
    )
    .await);
    assert!(
        !ranked["eligible"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["host"] == REMOTE_DEVICE_ID),
        "{ranked}"
    );

    // The reverse: uncordon from hub A returns B to active for every hub.
    let resumed =
        ok(set_machine_drain(&fx.local, REMOTE_DEVICE_ID, MachineDrainAction::Uncordon).await);
    assert_eq!(resumed["scope"], "fleet", "{resumed}");
    assert_eq!(resumed["drainState"], "active", "{resumed}");
    assert_eq!(
        drain_registry_for_host(&fx._remote).state(REMOTE_DEVICE_ID),
        DrainState::Active
    );
    assert_eq!(
        machine_drain_state(&fx.local, REMOTE_DEVICE_ID),
        DrainState::Active
    );
    // Before any new status read, hub A's cached status agrees: no stale "draining" behind the override.
    assert_eq!(
        fx.pen_links
            .cached_host_status(REMOTE_DEVICE_ID)
            .and_then(|s| s.drain_state),
        Some(DrainState::Active)
    );
    let (row, placement) = remote_row_and_placement(&hub_c.host).await;
    assert_eq!(row["drainState"], "active", "{row}");
    assert!(
        eligible_hosts(&placement).contains(&REMOTE_DEVICE_ID.to_owned()),
        "{placement}"
    );
    assert_eq!(
        machine_drain_state(&hub_c.host, REMOTE_DEVICE_ID),
        DrainState::Active
    );

    // Cordon is fleet-wide too, and its reverse as well.
    let cordoned =
        ok(set_machine_drain(&fx.local, REMOTE_DEVICE_ID, MachineDrainAction::Cordon).await);
    assert_eq!(cordoned["scope"], "fleet", "{cordoned}");
    assert_eq!(cordoned["drainState"], "cordoned", "{cordoned}");
    let (row, placement) = remote_row_and_placement(&hub_c.host).await;
    assert_eq!(row["drainState"], "cordoned", "{row}");
    assert!(
        skipped_reasons(&placement, REMOTE_DEVICE_ID).contains(&"cordoned".to_owned()),
        "{placement}"
    );
    let resumed =
        ok(set_machine_drain(&fx.local, REMOTE_DEVICE_ID, MachineDrainAction::Uncordon).await);
    assert_eq!(resumed["drainState"], "active", "{resumed}");
    let (row, _) = remote_row_and_placement(&hub_c.host).await;
    assert_eq!(row["drainState"], "active", "{row}");
    assert!(hub_c.links.is_bound_device(REMOTE_DEVICE_ID));
}

/// A stub peer B: answers the handshake (as an older GOAT 2 without `fleet.machine_drain/1`, or as a
/// current one), reads one request and drops the stream without answering.
struct StubPeerDialer {
    advertises_drain: bool,
    asked: Arc<AtomicUsize>,
}

#[async_trait]
impl PeerDialer for StubPeerDialer {
    async fn open_rpc_stream(&self, host: &str) -> Result<OpenedPeerStream, RemoteDialError> {
        if host != REMOTE_DEVICE_ID {
            return Err(RemoteDialError::UnknownPeer(host.to_owned()));
        }
        let asked = self.asked.clone();
        let advertises_drain = self.advertises_drain;
        let mut capabilities: Vec<String> = vec![
            "cards".into(),
            "host_status".into(),
            goat2_host::ws::peer::MESH_CAP_REMOTE_DISPATCH.into(),
            goat2_host::ws::peer::MESH_CAP_UI_REMOTE_SETTINGS.into(),
        ];
        if self.advertises_drain {
            capabilities.push(goat2_host_peer::peer::MESH_CAP_MACHINE_DRAIN.into());
        }
        let (client, server) = tokio::io::duplex(1 << 16);
        tokio::spawn(async move {
            let Ok(mut ws) = tokio_tungstenite::accept_async(server).await else {
                return;
            };
            let hello = HostFrame::MeshHello {
                hello: MeshHello {
                    protocol_version: 1,
                    min_protocol_version: 1,
                    capabilities,
                    host_version: "0.1.0".into(),
                },
                machine: MachineRef {
                    node_id: REMOTE_DEVICE_ID.into(),
                    name: "Remote Box".into(),
                },
            };
            let _ = ws
                .send(Message::Text(serde_json::to_string(&hello).unwrap().into()))
                .await;
            // A current peer first answers the drain fence read, as the real one does.
            if advertises_drain {
                let Some(Ok(Message::Text(read))) = ws.next().await else {
                    return;
                };
                let read: Value = serde_json::from_str(&read).unwrap();
                assert_eq!(read["body"]["action"], "read", "{read}");
                let answer = json!({
                    "reqId": read["reqId"],
                    "ok": true,
                    "value": {"nodeId": REMOTE_DEVICE_ID, "drainState": "active", "fence": "stub.0"},
                });
                let _ = ws.send(Message::Text(answer.to_string().into())).await;
            }
            // Count the change request that reaches it, then drop the stream without an answer.
            if let Some(Ok(_)) = ws.next().await {
                asked.fetch_add(1, Ordering::SeqCst);
            }
        });
        Ok(OpenedPeerStream {
            stream: peer_io(Vec::new(), client),
            peer_node_id: REMOTE_PEN_NODE.into(),
            peer_name: "Remote Box".into(),
            expect_device: Some(REMOTE_DEVICE_ID.into()),
        })
    }
}

#[tokio::test]
async fn older_or_unreachable_peer_keeps_hub_local_outbound_drain_and_uncordon_reverses_it() {
    let fx = setup_two_hosts().await;
    bind_remote_drain_registry(&fx);

    // Older B: nothing is sent; hub A excludes B for itself only.
    let asked = Arc::new(AtomicUsize::new(0));
    fx.local.set_peer_dialer(Arc::new(StubPeerDialer {
        advertises_drain: false,
        asked: asked.clone(),
    }));
    let cordoned =
        ok(set_machine_drain(&fx.local, REMOTE_DEVICE_ID, MachineDrainAction::Cordon).await);
    assert_eq!(cordoned["scope"], "outbound_only", "{cordoned}");
    assert_eq!(cordoned["fleetWide"], false, "{cordoned}");
    assert_eq!(cordoned["fallbackReason"], "remote_outdated", "{cordoned}");
    assert_eq!(cordoned["drainState"], "cordoned", "{cordoned}");
    assert_eq!(
        asked.load(Ordering::SeqCst),
        0,
        "no drain request reaches an older peer"
    );
    assert_eq!(
        drain_registry_for_host(&fx._remote).state(REMOTE_DEVICE_ID),
        DrainState::Active,
        "an older B is not changed"
    );
    assert_eq!(
        machine_drain_state(&fx.local, REMOTE_DEVICE_ID),
        DrainState::Cordoned
    );
    let resumed =
        ok(set_machine_drain(&fx.local, REMOTE_DEVICE_ID, MachineDrainAction::Uncordon).await);
    assert_eq!(resumed["scope"], "outbound_only", "{resumed}");
    assert_eq!(resumed["drainState"], "active", "{resumed}");
    assert_eq!(
        machine_drain_state(&fx.local, REMOTE_DEVICE_ID),
        DrainState::Active
    );

    // Unreachable B (real Pen dialer, link down): same fallback, named peer_unreachable.
    fx.local.set_peer_dialer(Arc::new(PenPeerDialer::new(
        fx.local.pen_links_slot().clone(),
    )));
    fx.remote_online.store(false, Ordering::SeqCst);
    let drained =
        ok(set_machine_drain(&fx.local, REMOTE_DEVICE_ID, MachineDrainAction::Drain).await);
    assert_eq!(drained["scope"], "outbound_only", "{drained}");
    assert_eq!(drained["fleetWide"], false, "{drained}");
    assert_eq!(drained["fallbackReason"], "peer_unreachable", "{drained}");
    assert_eq!(drained["drainState"], "draining", "{drained}");
    assert_eq!(
        machine_drain_state(&fx.local, REMOTE_DEVICE_ID),
        DrainState::Draining
    );
    let resumed =
        ok(set_machine_drain(&fx.local, REMOTE_DEVICE_ID, MachineDrainAction::Uncordon).await);
    assert_eq!(resumed["drainState"], "active", "{resumed}");
    assert_eq!(
        machine_drain_state(&fx.local, REMOTE_DEVICE_ID),
        DrainState::Active
    );
}

#[tokio::test]
async fn a_lost_answer_is_an_unknown_outcome_that_keeps_only_the_safe_local_exclusion() {
    let fx = setup_two_hosts().await;
    bind_remote_drain_registry(&fx);
    let asked = Arc::new(AtomicUsize::new(0));
    fx.local.set_peer_dialer(Arc::new(StubPeerDialer {
        advertises_drain: true,
        asked: asked.clone(),
    }));

    // The drain left for B but no answer came back: never reported as done.
    let res = set_machine_drain(&fx.local, REMOTE_DEVICE_ID, MachineDrainAction::Drain).await;
    let SurfaceResult::Error { error } = res else {
        panic!("a lost answer must not read as success: {res:?}");
    };
    assert_eq!(error.reason, "unknown_outcome", "{error:?}");
    assert_eq!(error.code, goat2_host::api::ErrorCode::UnknownOutcome);
    assert_eq!(asked.load(Ordering::SeqCst), 1, "the request reached B");
    // This hub keeps the safe side: it stops placing on B itself.
    assert_eq!(
        machine_drain_state(&fx.local, REMOTE_DEVICE_ID),
        DrainState::Draining
    );
    // host.status tells the two apart: this host excludes B, B itself still reports active.
    let (row, _) = remote_row_and_placement(&fx.local).await;
    assert_eq!(row["drainState"], "draining", "{row}");
    assert_eq!(row["reportedDrainState"], "active", "{row}");

    // A lost uncordon changes nothing here: the exclusion stays until B answers.
    let res = set_machine_drain(&fx.local, REMOTE_DEVICE_ID, MachineDrainAction::Uncordon).await;
    assert!(
        matches!(res, SurfaceResult::Error { ref error } if error.reason == "unknown_outcome"),
        "{res:?}"
    );
    assert_eq!(
        machine_drain_state(&fx.local, REMOTE_DEVICE_ID),
        DrainState::Draining
    );

    // B answers again: the fleet-wide uncordon succeeds and drops this hub's own exclusion.
    fx.local.set_peer_dialer(Arc::new(PenPeerDialer::new(
        fx.local.pen_links_slot().clone(),
    )));
    let resumed =
        ok(set_machine_drain(&fx.local, REMOTE_DEVICE_ID, MachineDrainAction::Uncordon).await);
    assert_eq!(resumed["scope"], "fleet", "{resumed}");
    assert_eq!(resumed["drainState"], "active", "{resumed}");
    assert!(drain_registry_for_host(&fx.local).snapshot().is_empty());
    assert_eq!(
        machine_drain_state(&fx.local, REMOTE_DEVICE_ID),
        DrainState::Active
    );
}

#[tokio::test]
async fn a_late_drain_request_never_undoes_a_later_change_on_the_target() {
    let fx = setup_two_hosts().await;
    bind_remote_drain_registry(&fx);
    let b = drain_registry_for_host(&fx._remote);
    let hub_a = Peer {
        node_id: LOCAL_PEN_NODE.to_owned(),
        name: "Local Mac".to_owned(),
    };
    let late = |fence: Option<String>| {
        goat2_host::mcp::remote_dispatch::PeerRpcRequest::new(
            "late-cordon",
            goat2_host::mcp::remote_dispatch::PeerRpcBody::MachineDrain {
                action: MachineDrainAction::Cordon,
                if_fence: fence,
            },
        )
    };

    // A cordon request is made against B's fence of that moment, then delayed.
    let read_then = b.fence();
    // Meanwhile hub A drains B and resumes it fleet-wide.
    ok(set_machine_drain(&fx.local, REMOTE_DEVICE_ID, MachineDrainAction::Drain).await);
    ok(set_machine_drain(&fx.local, REMOTE_DEVICE_ID, MachineDrainAction::Uncordon).await);
    assert_eq!(b.state(REMOTE_DEVICE_ID), DrainState::Active);
    assert_ne!(b.fence(), read_then);

    // The late cordon arrives: B refuses it and stays active.
    let answer = goat2_host::mcp::remote_dispatch::handle_peer_rpc_with_access(
        &fx._remote,
        &hub_a,
        late(Some(read_then)),
        Some(&fx.remote_access),
    )
    .await;
    assert!(!answer.ok, "{answer:?}");
    assert_eq!(answer.error.as_ref().unwrap().reason, "drain_changed");
    assert_eq!(b.state(REMOTE_DEVICE_ID), DrainState::Active);

    // A change without a fence is refused; one naming the current fence applies.
    let answer = goat2_host::mcp::remote_dispatch::handle_peer_rpc_with_access(
        &fx._remote,
        &hub_a,
        late(None),
        Some(&fx.remote_access),
    )
    .await;
    assert_eq!(answer.error.as_ref().unwrap().reason, "missing_fence");
    let answer = goat2_host::mcp::remote_dispatch::handle_peer_rpc_with_access(
        &fx._remote,
        &hub_a,
        late(Some(b.fence())),
        Some(&fx.remote_access),
    )
    .await;
    assert!(answer.ok, "{answer:?}");
    assert_eq!(b.state(REMOTE_DEVICE_ID), DrainState::Cordoned);
    assert_eq!(answer.value.unwrap()["fence"], json!(b.fence()));
}

#[tokio::test]
async fn a_no_op_change_still_moves_the_fence_so_an_older_reversal_cannot_pass() {
    let fx = setup_two_hosts().await;
    bind_remote_drain_registry(&fx);
    let b = drain_registry_for_host(&fx._remote);
    let hub_a = Peer {
        node_id: LOCAL_PEN_NODE.to_owned(),
        name: "Local Mac".to_owned(),
    };
    // B is draining; an uncordon is made against B's fence now, then delayed.
    ok(set_machine_drain(&fx.local, REMOTE_DEVICE_ID, MachineDrainAction::Drain).await);
    let read_then = b.fence();
    // Someone drains B again: nothing changes, but the request is accepted, so the fence moves.
    let again = ok(set_machine_drain(&fx.local, REMOTE_DEVICE_ID, MachineDrainAction::Drain).await);
    assert_eq!(again["drainState"], "draining", "{again}");
    assert_ne!(
        b.fence(),
        read_then,
        "an accepted no-op still advances the fence"
    );
    // The delayed uncordon arrives and is refused: B keeps draining.
    let answer = goat2_host::mcp::remote_dispatch::handle_peer_rpc_with_access(
        &fx._remote,
        &hub_a,
        goat2_host::mcp::remote_dispatch::PeerRpcRequest::new(
            "late-uncordon",
            goat2_host::mcp::remote_dispatch::PeerRpcBody::MachineDrain {
                action: MachineDrainAction::Uncordon,
                if_fence: Some(read_then),
            },
        ),
        Some(&fx.remote_access),
    )
    .await;
    assert_eq!(
        answer.error.as_ref().unwrap().reason,
        "drain_changed",
        "{answer:?}"
    );
    assert_eq!(b.state(REMOTE_DEVICE_ID), DrainState::Draining);
}

/// Fenced changes racing unfenced local ones: the fence check, the change and the fence advance are one step, so
/// no two fenced changes ever succeed on the same fence.
#[test]
fn fenced_changes_racing_local_ones_never_both_pass_on_one_fence() {
    let registry = Arc::new(goat2_host::control::machine::MachineDrainRegistry::new());
    let wins = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let threads: Vec<_> = (0..8)
        .map(|t| {
            let registry = registry.clone();
            let wins = wins.clone();
            std::thread::spawn(move || {
                for i in 0..300 {
                    let action = if (t + i) % 2 == 0 {
                        MachineDrainAction::Cordon
                    } else {
                        MachineDrainAction::Uncordon
                    };
                    if t % 4 == 3 {
                        // A local change on the machine itself (no fence).
                        registry.apply_action("node-1", action, 0, None).unwrap();
                        continue;
                    }
                    let fence = registry.fence();
                    if registry
                        .apply_action("node-1", action, 0, Some(&fence))
                        .is_ok()
                    {
                        wins.lock().unwrap().push(fence);
                    }
                }
            })
        })
        .collect();
    for thread in threads {
        thread.join().unwrap();
    }
    let wins = wins.lock().unwrap();
    let unique: BTreeSet<&String> = wins.iter().collect();
    assert!(!wins.is_empty());
    assert_eq!(
        unique.len(),
        wins.len(),
        "two fenced changes passed on one fence"
    );
}

#[tokio::test]
async fn a_full_peer_without_manage_settings_cannot_drain_this_machine() {
    let fx = setup_two_hosts().await;
    bind_remote_drain_registry(&fx);
    // B demotes hub A to a worker: A may still dispatch threads but not change B's drain state.
    fx.remote_access
        .set_member_role(LOCAL_PEN_NODE, goat2_host::ws::peer::PeerRole::Worker);
    let res = set_machine_drain(&fx.local, REMOTE_DEVICE_ID, MachineDrainAction::Cordon).await;
    let SurfaceResult::Error { error } = res else {
        panic!("a worker must not cordon B: {res:?}");
    };
    assert_eq!(error.reason, "not_allowed", "{error:?}");
    assert_eq!(
        drain_registry_for_host(&fx._remote).state(REMOTE_DEVICE_ID),
        DrainState::Active
    );
}

#[tokio::test]
async fn hidden_machine_leaves_host_status_placement_and_all_hosts_list_until_unhidden() {
    let fx = setup_two_hosts().await;
    assert_eq!(all_hosts_peers(&fx.local), vec![REMOTE_PEN_NODE.to_owned()]);

    let hidden = ok(set_machine_hidden(&fx.local, REMOTE_DEVICE_ID, true));
    assert_eq!(hidden["hidden"], true, "{hidden}");
    // Fleet rows keep the machine, marked hidden (inspection).
    let snapshot = WsHost::fleet(&fx.local).unwrap().unwrap();
    let row = snapshot
        .machines
        .iter()
        .find(|m| m.status.machine.node_id == REMOTE_DEVICE_ID)
        .expect("a hidden machine stays in the fleet rows");
    assert_eq!(row.status.hidden, Some(true));
    // thread.list allHosts no longer asks it, so it never shows in unavailableHosts.
    assert!(all_hosts_peers(&fx.local).is_empty());
    // host.status leaves it out of hosts and placement and names it in hiddenHosts.
    let value = ok(host_status::execute(
        &fx.local,
        HostStatusArgs {
            placement: Some(HostStatusPlacementArgs::default()),
            ..Default::default()
        },
    )
    .await);
    assert!(
        !value["hosts"]
            .as_array()
            .unwrap()
            .iter()
            .any(|h| h["host"] == REMOTE_DEVICE_ID),
        "{value}"
    );
    assert_eq!(value["hiddenHosts"][0]["host"], REMOTE_DEVICE_ID, "{value}");
    assert!(!eligible_hosts(&value["placement"]).contains(&REMOTE_DEVICE_ID.to_owned()));

    // Unhide restores every view.
    let shown = ok(set_machine_hidden(&fx.local, REMOTE_DEVICE_ID, false));
    assert_eq!(shown["hidden"], false, "{shown}");
    assert_eq!(all_hosts_peers(&fx.local), vec![REMOTE_PEN_NODE.to_owned()]);
    let (row, placement) = remote_row_and_placement(&fx.local).await;
    assert_eq!(row["host"], REMOTE_DEVICE_ID);
    assert!(
        eligible_hosts(&placement).contains(&REMOTE_DEVICE_ID.to_owned()),
        "{placement}"
    );
    let snapshot = WsHost::fleet(&fx.local).unwrap().unwrap();
    assert!(
        snapshot
            .machines
            .iter()
            .any(|m| m.status.machine.node_id == REMOTE_DEVICE_ID && m.status.hidden.is_none())
    );

    // An unknown device is refused.
    let res = set_machine_hidden(&fx.local, "no-such-device", true);
    assert!(
        matches!(res, SurfaceResult::Error { ref error } if error.reason == "machine_not_found"),
        "{res:?}"
    );
}
