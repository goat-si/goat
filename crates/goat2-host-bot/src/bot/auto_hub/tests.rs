use super::*;
pub(in crate::bot) use transfer::tests::write_during_copy;

#[test]
fn rolling_upgrade_order_never_decides_the_owner() {
    let stale = Rank {
        latest: 11,
        main: 11,
        members: 0,
    };
    let active = Rank {
        latest: 14,
        main: 13,
        members: 1,
    };
    let mut machines = vec![
        ("first", stale),
        ("second", active),
        ("third", Rank::default()),
    ];
    for _ in 0..machines.len() {
        assert_eq!(winner("first", &machines), Some("second"));
        machines.rotate_left(1);
    }
    assert_eq!(
        winner("second", &[("first", stale), ("second", stale)]),
        Some("second")
    );
    assert_eq!(winner("absent", &[("b", active), ("a", active)]), Some("a"));
}

#[test]
fn enrollment_never_accepts_a_redirect_to_another_record() {
    let pinned = Assignment {
        mesh: "fixture".into(),
        founder: "first".into(),
        origin: "second".into(),
        cluster: uuid::Uuid::new_v4().to_string(),
        operation: uuid::Uuid::new_v4().to_string(),
    };
    let other = Assignment {
        cluster: uuid::Uuid::new_v4().to_string(),
        ..pinned.clone()
    };
    assert!(pinned.accepts("first", &pinned));
    assert!(!pinned.accepts("third", &pinned));
    assert!(!pinned.accepts("first", &other));
    assert_ne!(pinned.digest().unwrap(), other.digest().unwrap());
}

// A follower can call the leader, which calls the replica back. Give
// each peer its own task as on the wire, instead of stacking all three
// dispatchers on the caller's test thread.
pub(super) fn serve(
    host: Host,
    mesh: Mesh,
    peer: String,
    request: Value,
) -> futures_util::future::BoxFuture<'static, Result<Value>> {
    Box::pin(async move { dispatch(&host, &mesh, &peer, request).await })
}

/// The application handshake uses the same typed request dispatcher. Only the authenticated
/// delivery and Raft stream transport are in process. Each host owns its real disk and OpenRaft.
struct Route {
    sender: String,
    remotes: Vec<std::sync::Weak<ControlPlaneHandle>>,
}
impl crate::control_plane::RaftDialer for Route {
    fn dial(&self, target: u64, _addr: &str) -> crate::control_plane::RaftDialFuture {
        let dest = self
            .remotes
            .iter()
            .filter_map(std::sync::Weak::upgrade)
            .find(|cp| cp.node().is_some_and(|n| n.id() == target));
        let sender = self.sender.clone();
        Box::pin(async move {
            let dest = dest
                .filter(|d| d.node().is_some_and(|n| n.id() == target))
                .ok_or_else(|| std::io::Error::other("route offline"))?;
            let (client, server) = tokio::io::duplex(256 * 1024);
            tokio::spawn(async move {
                dest.serve_verified_stream(sender, server, std::future::pending())
                    .await;
            });
            Ok(Box::pin(client) as crate::control_plane::BoxedRaftStream)
        })
    }
}

#[derive(Debug)]
pub(super) struct TestMesh {
    pub(super) me: String,
    pub(super) peers: std::sync::Weak<BTreeMap<String, Host>>,
}

impl TestMesh {
    pub(super) fn mesh(&self) -> Result<Mesh> {
        let hosts = self.peers.upgrade().ok_or("fixture closed")?;
        Ok(Mesh {
            scope: "fixture".into(),
            me: self.me.clone(),
            founder: Some("first".to_owned()),
            peers: hosts
                .keys()
                .filter(|id| **id != self.me)
                .map(|id| (id.clone(), id.clone()))
                .collect(),
            fixtures: Some(hosts),
        })
    }
}

/// The person's opt-in to background standby copies. Production starts with it off.
pub(crate) fn replicate(host: &Host, on: bool) {
    host.settings_store()
        .update(|s| s.hub_standby_replication = on)
        .unwrap();
}

pub(crate) async fn link(a: &Host, b: &Host) -> Arc<BTreeMap<String, Host>> {
    replicate(a, true);
    replicate(b, true);
    link_default(a, b).await
}

/// [link] with the settings a new installation has.
pub(crate) async fn link_default(a: &Host, b: &Host) -> Arc<BTreeMap<String, Host>> {
    let peers = Arc::new(BTreeMap::from([
        ("first".to_string(), a.clone()),
        ("second".to_string(), b.clone()),
    ]));
    for (here, there, who) in [(a, b, "first"), (b, a, "second")] {
        here.control_plane().attach_transport(
            Arc::new(Route {
                sender: who.into(),
                remotes: vec![Arc::downgrade(&there.control_plane())],
            }),
            None,
        );
        let coordinator = &here.bot_services().auto_hub;
        coordinator
            .test_mesh
            .set(TestMesh {
                me: who.to_owned(),
                peers: Arc::downgrade(&peers),
            })
            .unwrap();
        coordinator.wake.notify_one();
    }
    let second = Mesh::current(b).unwrap();
    tokio::time::timeout(Duration::from_secs(50), async {
        loop {
            if state(a).await.is_ok_and(|h| h.owner == "second")
                && state(b).await.is_ok_and(|h| h.roster.len() == 2)
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("both desktops joined the elected Hub");
    assert!(
        dispatch(b, &second, "stranger", json(Request::Describe).unwrap())
            .await
            .is_err()
    );
    let h = state(b).await.unwrap();
    let outsider = Request::Switch {
        cluster: node(b).unwrap().lineage().id.clone(),
        generation: h.generation,
        target: "first".into(),
        takeover: false,
    };
    assert!(
        dispatch(b, &second, "stranger", json(outsider).unwrap())
            .await
            .is_err()
    );
    assert_eq!(state(b).await.unwrap().generation, h.generation);
    peers
}

pub(crate) async fn move_home(a: &Host, b: &Host) {
    let mut requested = false;
    let mut last = String::new();
    let deadline = tokio::time::Instant::now()
        + Duration::from_millis(pool_brain::AUTO_BRAIN_TTL_MS)
        + Duration::from_secs(60);
    loop {
        let owner = state(b).await.unwrap();
        if !requested && owner.clean.is_some() {
            match transfer::switch(b, "first", false).await {
                Ok(()) => requested = true,
                Err(err) => last = err,
            }
        }
        if owner.owner == "first"
            && owner.ready()
            && state(a)
                .await
                .is_ok_and(|h| h.ready() && h.owner == "first")
        {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "switch timed out: {last}, requested={requested}, phase={:?}",
            owner.transfer
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

pub(crate) async fn join_learners(
    hosts: &BTreeMap<String, Host>,
) -> (Vec<tokio::sync::MutexGuard<'_, ()>>, BTreeSet<u64>) {
    for host in hosts.values() {
        replicate(host, true);
    }
    join_learners_default(hosts).await
}

/// Lets the control planes of these computers reach each other.
pub(crate) fn route(hosts: &BTreeMap<String, Host>) {
    for (name, host) in hosts {
        host.control_plane().attach_transport(
            Arc::new(Route {
                sender: name.clone(),
                remotes: hosts
                    .values()
                    .map(|h| Arc::downgrade(&h.control_plane()))
                    .collect(),
            }),
            None,
        );
    }
}

pub(crate) async fn join_learners_default(
    hosts: &BTreeMap<String, Host>,
) -> (Vec<tokio::sync::MutexGuard<'_, ()>>, BTreeSet<u64>) {
    use crate::control_plane::PeerEndpoint;
    let owner = &hosts["first"];
    let mut locks = Vec::new();
    for host in hosts.values() {
        locks.push(host.bot_services().auto_hub.transitions.lock().await);
    }
    route(hosts);
    let n = node(owner).unwrap();
    let cluster = &n.lineage().id;
    propose(
        &n,
        HubCommand::Assign {
            generation: 1,
            digest: "a".repeat(64),
        },
    )
    .await
    .unwrap();
    let mut voters = BTreeSet::from([n.id()]);
    for name in hosts.keys().map(String::as_str).filter(|n| *n != "first") {
        let id = ControlPlaneHandle::auto_node_id(cluster, name);
        voters.insert(id);
        propose(
            &n,
            HubCommand::Reserve {
                generation: 1,
                machine: name.into(),
                candidate: id,
            },
        )
        .await
        .unwrap();
        hosts[name]
            .control_plane()
            .adopt_learner(
                cluster,
                id,
                ClusterPeerConfig::new(n.id(), "first").with_pen_node_id("first"),
            )
            .await
            .unwrap();
        owner.control_plane().peers().upsert_peer(PeerEndpoint {
            node_id: id,
            machine_id: name.into(),
            pen_node_id: name.into(),
            noise_pub: None,
        });
        owner.control_plane().add_learner(id, name).await.unwrap();
        node(&hosts[name])
            .unwrap()
            .record_entry_format()
            .await
            .unwrap();
    }
    (locks, voters)
}

pub(crate) fn connect_learner(hosts: &BTreeMap<String, Host>) -> Arc<BTreeMap<String, Host>> {
    connect_from(hosts, "first")
}

pub(crate) fn connect_from(
    hosts: &BTreeMap<String, Host>,
    me: &str,
) -> Arc<BTreeMap<String, Host>> {
    let peers = Arc::new(hosts.clone());
    hosts[me]
        .bot_services()
        .auto_hub
        .test_mesh
        .set(TestMesh {
            me: me.into(),
            peers: Arc::downgrade(&peers),
        })
        .unwrap();
    peers
}

pub(crate) async fn clean(owner: &Host) -> goat2_control::state::HubReceipt {
    let mut last_error = None;
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            if let Err(error) = transfer::tick(owner).await {
                last_error = Some(error);
            }
            if let Some(clean) = state(owner).await.unwrap().clean {
                return clean.receipts.into_iter().next().unwrap();
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("compatible learner did not certify the snapshot: {last_error:?}"))
}

/// Each routine's next run in the owner's next verified copy, read back from the receiver
/// (#6215).
pub(crate) async fn copied_routines(
    owner: &Host,
    receiver: &Host,
) -> BTreeMap<String, Option<i64>> {
    let receipt = clean(owner).await;
    let body = transfer::replica_bytes(receiver, &receipt).await;
    let manifest: serde_json::Value = serde_json::from_slice(&body).unwrap();
    manifest["routines"]
        .as_array()
        .unwrap()
        .iter()
        .map(|routine| {
            (
                routine["id"].as_str().unwrap().to_owned(),
                routine["next"].as_i64(),
            )
        })
        .collect()
}

/// Stop or resume the receiver's acceptance of Hub copies.
pub(crate) fn refuse_copies(receiver: &Host, refuse: bool) {
    receiver
        .bot_services()
        .auto_hub
        .refuse_copies
        .store(refuse, std::sync::atomic::Ordering::Relaxed);
}

/// The host answers as a build from before thread boards and proactive settings in a Hub copy.
pub(crate) fn without_newer_formats(host: &Host) {
    set(&host.bot_services().auto_hub.legacy_archive);
}

pub(crate) async fn legacy_learner(
    hosts: &BTreeMap<String, Host>,
    send: impl AsyncFn(&'static str),
) {
    use std::sync::atomic::Ordering;
    let (_locks, _) = join_learners(hosts).await;
    let _peers = connect_learner(hosts);
    let owner = &hosts["first"];
    let learner = &hosts["second"];
    let legacy = &learner.bot_services().auto_hub.legacy_archive;
    legacy.store(true, Ordering::Relaxed);
    assert_eq!(clean(owner).await.replica, "second");
    let write = transfer::begin(owner).await.unwrap();
    archive::boards::tests::busy_board(owner).await;
    drop(write);
    transfer::interrupt_seal(owner).await;
    let sealed = state(owner).await.unwrap();
    assert!(sealed.dirty.as_ref().unwrap().replicas.contains("second"));
    tokio::time::timeout(Duration::from_secs(10), async {
        while state(learner).await.unwrap().dirty != sealed.dirty {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("learner applied the sealed revision");
    let result = transfer::tick(owner).await;
    if let Err(reason) = transfer::begin(owner).await {
        panic!("next write refused: {reason}, seal result: {result:?}");
    }
    result.unwrap();
    send("after board creation").await;
    send("still writable").await;
    let pending = state(owner).await.unwrap();
    assert!(pending.clean.is_none());
    assert!(pending.dirty.unwrap().replicas.is_empty());
    assert!(transfer::switch(owner, "second", false).await.is_err());
    assert_eq!(state(owner).await.unwrap().revision, pending.revision);
    legacy.store(false, Ordering::Relaxed);
    let receipt = clean(owner).await;
    assert!(receipt.revision > sealed.revision);
    let body = transfer::replica_bytes(learner, &receipt).await;
    let wire = std::str::from_utf8(&body).unwrap();
    assert!(
        wire.contains("\"boards\"")
            && wire.contains("after board creation")
            && wire.contains("still writable")
    );
}

pub(crate) async fn mixed_learners(hosts: &BTreeMap<String, Host>) {
    let (_locks, _) = join_learners(hosts).await;
    let _peers = connect_learner(hosts);
    let owner = &hosts["first"];
    hosts["second"]
        .bot_services()
        .auto_hub
        .legacy_archive
        .store(true, std::sync::atomic::Ordering::Relaxed);
    let write = transfer::begin(owner).await.unwrap();
    archive::boards::tests::busy_board(owner).await;
    drop(write);
    let receipt = clean(owner).await;
    assert_eq!(receipt.replica, "third");
    let body = transfer::replica_bytes(&hosts["third"], &receipt).await;
    assert!(
        serde_json::from_slice::<Value>(&body)
            .unwrap()
            .get("boards")
            .is_some()
    );
    // A reachable but ineligible learner cannot invalidate a good copy every tick.
    transfer::tick(owner).await.unwrap();
    let hub = state(owner).await.unwrap();
    assert_eq!(hub.revision, receipt.revision);
    assert_eq!(hub.clean.unwrap().receipts, [receipt]);
}

/// The first three hosts vote and reach each other, the first owning the Hub. Others stay learners.
pub(crate) async fn hub_state(host: &Host) -> Result<HubState> {
    state(host).await
}

pub(crate) async fn full_mesh_voters(
    hosts: &BTreeMap<String, Host>,
) -> (
    Vec<tokio::sync::MutexGuard<'_, ()>>,
    Arc<BTreeMap<String, Host>>,
) {
    for host in hosts.values() {
        replicate(host, true);
    }
    full_mesh_voters_default(hosts).await
}

pub(crate) async fn full_mesh_voters_default(
    hosts: &BTreeMap<String, Host>,
) -> (
    Vec<tokio::sync::MutexGuard<'_, ()>>,
    Arc<BTreeMap<String, Host>>,
) {
    let (locks, _) = join_learners_default(hosts).await;
    let voters = ["first", "second", "third"]
        .map(|name| node(&hosts[name]).unwrap().id())
        .into();
    let peers = Arc::new(hosts.clone());
    for (name, host) in hosts {
        host.bot_services()
            .auto_hub
            .test_mesh
            .set(TestMesh {
                me: name.clone(),
                peers: Arc::downgrade(&peers),
            })
            .unwrap();
    }
    let n = node(&hosts["first"]).unwrap();
    let challenges = n.auto_begin_voters(voters).await.unwrap().unwrap();
    let mut receipts = BTreeMap::new();
    for (name, challenge) in challenges {
        let voter = node(&hosts[&name]).unwrap();
        let receipt = tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                if let Ok(r) = voter.auto_ack_voters("first", &challenge).await {
                    return r;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        receipts.insert(name, receipt);
    }
    n.auto_finish_voters(receipts).await.unwrap();
    assert_eq!(n.metrics_view().voters.len(), 3);
    let cluster = n.lineage().id.clone();
    for (name, host) in hosts {
        for other in hosts.keys().filter(|o| *o != name && o.as_str() != "first") {
            host.control_plane()
                .peers()
                .upsert_peer(crate::control_plane::PeerEndpoint {
                    node_id: ControlPlaneHandle::auto_node_id(&cluster, other),
                    machine_id: other.clone(),
                    pen_node_id: other.clone(),
                    noise_pub: None,
                });
        }
    }
    (locks, peers)
}

/// Raft leadership moves to the second voter, which confirms its quorum and hears the third.
pub(super) async fn lead_from_second(hosts: &BTreeMap<String, Host>) {
    let n = node(&hosts["first"]).unwrap();
    let second = node(&hosts["second"]).unwrap();
    n.raft()
        .trigger()
        .transfer_leader(second.id())
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(12), async {
        while !(second.metrics_view().leading
            && second.metrics_view().quorum_fresh
            && transfer::online(&hosts["second"]).await.contains("third"))
        {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the second desktop leads, confirms its quorum and hears the third");
}

fn set(flag: &std::sync::atomic::AtomicBool) {
    flag.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// Review round 1: a leader that is not the owner cannot read the roster journals, so on an idle
/// tick it must not treat a peer without board/1 as a receiver: the board copy stays clean.
pub(crate) async fn remote_leader_keeps_board_receipt(hosts: &BTreeMap<String, Host>) {
    let (_locks, _peers) = full_mesh_voters(hosts).await;
    let owner = &hosts["first"];
    set(&hosts["third"].bot_services().auto_hub.legacy_archive);
    let write = transfer::begin(owner).await.unwrap();
    archive::boards::tests::busy_board(owner).await;
    drop(write);
    let receipt = clean(owner).await;
    assert_eq!(receipt.replica, "second");
    lead_from_second(hosts).await;
    let tick = transfer::tick(&hosts["second"]).await;
    let after = state(&hosts["second"]).await.unwrap();
    assert_eq!(
        (after.revision, after.clean.map(|c| c.receipts)),
        (receipt.revision, Some(vec![receipt])),
        "an idle tick on a leader that is not the owner keeps the board copy (tick: {tick:?})"
    );
}

/// Review round 2: with no boards, a peer without board/1 is a full receiver. When the other
/// replica fails, a write through a leader that is not the owner still gets its copy there.
pub(crate) async fn remote_leader_keeps_a_legacy_replica_without_boards(
    hosts: &BTreeMap<String, Host>,
) {
    let (_locks, _peers) = full_mesh_voters(hosts).await;
    let owner = &hosts["first"];
    set(&hosts["third"].bot_services().auto_hub.legacy_archive);
    lead_from_second(hosts).await;
    set(&hosts["second"].bot_services().auto_hub.refuse_copies);
    let start = state(owner).await.unwrap().revision;
    drop(transfer::begin(owner).await.unwrap());
    let mut last = None;
    let receipts = tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            last = Some(transfer::tick(owner).await);
            let hub = state(owner).await.unwrap();
            if hub.revision > start
                && let Some(clean) = hub.clean
            {
                return clean.receipts;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("no replica certified the write (last tick: {last:?})"));
    assert_eq!(
        receipts
            .iter()
            .map(|r| r.replica.as_str())
            .collect::<Vec<_>>(),
        ["third"]
    );
}

/// Keep Raft delivery up while the application protocol is unavailable.
pub(crate) async fn with_unavailable_replicas(
    hosts: &BTreeMap<String, Host>,
    move_leader: bool,
    exercise: impl AsyncFn(&'static str),
) {
    let (_locks, voters) = join_learners(hosts).await;
    let owner = &hosts["first"];
    let n = node(owner).unwrap();
    let challenges = n.auto_begin_voters(voters).await.unwrap().unwrap();
    let mut receipts = BTreeMap::new();
    for (name, challenge) in challenges {
        let voter = node(&hosts[&name]).unwrap();
        let receipt = tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                if let Ok(r) = voter.auto_ack_voters("first", &challenge).await {
                    return r;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        receipts.insert(name, receipt);
    }
    n.auto_finish_voters(receipts).await.unwrap();
    assert_eq!(n.metrics_view().voters.len(), 3);
    assert!(transfer::begin(&hosts["second"]).await.is_err());
    // Lose a non-owner entirely. The other voter still answers Raft but
    // cannot handle a Fleet Hub RPC (for example during a rolling upgrade).
    hosts["third"].control_plane().shutdown().await;
    if move_leader {
        let second = node(&hosts["second"]).unwrap();
        n.raft()
            .trigger()
            .transfer_leader(second.id())
            .await
            .unwrap();
        n.raft()
            .wait(Some(Duration::from_secs(12)))
            .metrics(
                |m| m.current_leader == Some(second.id()),
                "the second desktop leads Raft",
            )
            .await
            .unwrap();
        assert_eq!(state(owner).await.unwrap().owner, "first");
        exercise("follower owner turn").await;
        let current = state(owner).await.unwrap();
        assert!(current.dirty.is_some() && current.clean.is_none());
        let dirty = current.dirty.clone().unwrap();
        let stale = goat2_control::state::HubDirty {
            fence: dirty.fence + 1,
            ..dirty.clone()
        };
        for (sender, command) in [
            (current.reservations["third"], HubCommand::Dirty { dirty }),
            (n.id(), HubCommand::Dirty { dirty: stale }),
            (
                n.id(),
                HubCommand::Clean {
                    clean: goat2_control::state::HubClean { receipts: vec![] },
                },
            ),
        ] {
            use goat2_control::{
                ControlProposeReply, RaftReply, RaftRequest, RaftResponse, RaftRpc,
            };
            let response = second
                .handle(RaftRequest {
                    lineage: n.lineage().clone(),
                    rpc: RaftRpc::ControlPropose {
                        from: sender,
                        origin: n.lineage().clone(),
                        cmd: command.into(),
                    },
                })
                .await;
            assert!(
                matches!(response, RaftResponse::Reply(RaftReply::ControlPropose(
                ControlProposeReply::Rejected { reason }
            )) if reason == "unauthorized")
            );
        }
        let peers = Arc::new(hosts.clone());
        for name in ["first", "second"] {
            hosts[name]
                .bot_services()
                .auto_hub
                .test_mesh
                .set(TestMesh {
                    me: name.into(),
                    peers: Arc::downgrade(&peers),
                })
                .unwrap();
        }
        let coordinator = &owner.bot_services().auto_hub;
        // B can certify itself but C, the standby of this revision, is offline. Lose the
        // response that carries the committed replacement, before B can certify it.
        let pending = current.dirty.unwrap();
        assert_eq!(pending.replicas, ["second".to_owned()].into());
        let dirty = goat2_control::state::HubDirty {
            previous_revision: current.revision,
            replicas: ["third".to_owned()].into(),
            ..pending
        };
        let (index, response) = n
            .propose_or_forward(HubCommand::Dirty { dirty }.into())
            .await
            .unwrap();
        assert!(
            matches!(response, Response::HubApplied { .. }),
            "{response:?}"
        );
        n.raft()
            .wait(Some(Duration::from_secs(10)))
            .metrics(
                |m| m.last_applied.is_some_and(|l| l.index() >= index),
                "owner applied the offline standby",
            )
            .await
            .unwrap();
        let current = state(owner).await.unwrap();
        *coordinator.lose_reply.lock().unwrap() = Some("Complete");
        transfer::tick(owner).await.unwrap();
        assert!(coordinator.lose_reply.lock().unwrap().is_none());
        let recovered = state(&hosts["second"]).await.unwrap();
        assert_eq!(recovered.revision, current.revision + 1);
        let receipts = recovered.clean.unwrap().receipts;
        assert_eq!(receipts.len(), 1);
        assert_eq!(receipts[0].replica, "second");
        assert_eq!(receipts[0].revision, recovered.revision);
        for kind in ["Complete", "Reserve"] {
            tokio::time::timeout(Duration::from_secs(15), async {
                while state(owner).await.unwrap().dirty.is_some() {
                    tokio::task::yield_now().await;
                }
            })
            .await
            .unwrap();
            *coordinator.lose_reply.lock().unwrap() = Some(kind);
            exercise(kind).await;
            // Drive the coordinator explicitly while this fixture owns its lock.
            transfer::tick(owner).await.unwrap();
            assert!(coordinator.lose_reply.lock().unwrap().is_none());
            assert!(state(&hosts["second"]).await.unwrap().clean.is_some());
        }
        return;
    }
    let inputs = [
        "initial disconnected turn",
        "another disconnected turn",
        "after interrupted seal",
    ];
    exercise(inputs[0]).await;
    let first = state(owner).await.unwrap();
    assert!(first.dirty.is_some() && first.clean.is_none());
    exercise(inputs[1]).await;
    // Channel delivery needs a receipt even though both local turns succeeded.
    let delivery = owner.bot_runtime().begin_bot_write(owner).await.unwrap();
    assert!(
        delivery.seal(owner).await.is_err(),
        "unverified local delivery"
    );
    assert_eq!(state(owner).await.unwrap().revision, first.revision);
    transfer::interrupt_seal(owner).await;
    exercise(inputs[2]).await;
    let dirty = state(owner).await.unwrap();
    assert!(dirty.revision > first.revision);
    assert!(dirty.dirty.is_some() && dirty.clean.is_none());
    assert!(transfer::switch(owner, "second", true).await.is_err());
    let peers = Arc::new(hosts.clone());
    owner
        .bot_services()
        .auto_hub
        .test_mesh
        .set(TestMesh {
            me: "first".into(),
            peers: Arc::downgrade(&peers),
        })
        .unwrap();
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            if transfer::tick(owner).await.is_ok() && state(owner).await.unwrap().clean.is_some() {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("returning receivers certify the pending revision");
    let clean = state(owner).await.unwrap();
    assert!(clean.dirty.is_none());
    let receipts = clean.clean.unwrap().receipts;
    assert_eq!(receipts.len(), 1);
    assert_eq!(receipts[0].replica, "second");
    let body = transfer::replica_bytes(&hosts["second"], &receipts[0]).await;
    for input in inputs {
        assert!(
            body.windows(input.len())
                .any(|chunk| chunk == input.as_bytes())
        );
    }

    let coordinator = &owner.bot_services().auto_hub;
    *coordinator.lose_reply.lock().unwrap() = Some("Acknowledge");
    exercise("lost acknowledgment").await;
    // The follower can still be applying Dirty at the first seal attempt.
    tokio::time::timeout(Duration::from_secs(10), async {
        while coordinator.lose_reply.lock().unwrap().is_some() {
            transfer::tick(owner).await.unwrap();
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("receiver stored the copy and lost the ack");
    let pending = state(owner).await.unwrap();
    assert!(pending.dirty.is_some() && pending.clean.is_none());
}

pub(crate) async fn expire_during_seal(
    host: &Host,
    thread: &goat2_contracts::ThreadId,
    send: impl Future<Output = ()>,
) {
    let seal = transfer::hold_seal(host);
    pool_brain::set_permit(host, thread, None);
    let expire = async {
        while !pool_brain::expire_permit(host, thread) {
            tokio::task::yield_now().await;
        }
        drop(seal);
    };
    tokio::time::timeout(Duration::from_secs(10), async {
        tokio::join!(send, expire);
    })
    .await
    .unwrap();
}

pub(crate) async fn slow_replica(hosts: &BTreeMap<String, Host>) {
    let (_locks, _peers) = full_mesh_voters(hosts).await;
    transfer::tests::blocked_receiver(&hosts["first"], &[&hosts["second"], &hosts["third"]]).await;
}

pub(crate) async fn flush_admits_writes(hosts: &BTreeMap<String, Host>) {
    let (_locks, _peers) = full_mesh_voters(hosts).await;
    transfer::tests::flush_admits_writes(&hosts["first"], &[&hosts["second"], &hosts["third"]])
        .await;
}

pub(crate) async fn stalled_receiver(hosts: &BTreeMap<String, Host>) {
    let (_locks, _peers) = full_mesh_voters(hosts).await;
    let owner = &hosts["first"];
    transfer::tests::stalled_receiver(owner, &hosts["second"], &hosts["third"]).await;
    transfer::tests::move_waits_for_claim(owner, "second").await;
    for name in ["second", "third"] {
        refuse_copies(&hosts[name], true);
    }
    transfer::tests::refused_copies_back_off(owner).await;
}

/// The owner reaches every host except those named, and has noticed.
pub(super) async fn reach_all_but(hosts: &BTreeMap<String, Host>, away: &[&str]) {
    let owner = &hosts["first"];
    let here = hosts.keys().filter(|h| !away.contains(&h.as_str()));
    let expected: BTreeSet<String> = here.cloned().collect();
    owner.control_plane().attach_transport(
        Arc::new(Route {
            sender: "first".into(),
            remotes: expected
                .iter()
                .map(|h| Arc::downgrade(&hosts[h].control_plane()))
                .collect(),
        }),
        None,
    );
    tokio::time::timeout(Duration::from_secs(20), async {
        while transfer::online(owner).await != expected {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("owner sees who is online");
}

pub(super) async fn holders(owner: &Host) -> Vec<String> {
    let clean = state(owner).await.unwrap().clean.expect("a clean copy");
    clean.receipts.into_iter().map(|r| r.replica).collect()
}

/// A Hub copy goes to the voter majority, not to the whole fleet, and stays where it is while
/// that majority holds it.
pub(crate) async fn copies_only_to_the_quorum(hosts: &BTreeMap<String, Host>) {
    let (_locks, _peers) = full_mesh_voters(hosts).await;
    let owner = &hosts["first"];
    reach_all_but(hosts, &[]).await;
    clean(owner).await;
    assert_eq!(holders(owner).await, ["second"]);
    drop(transfer::begin(owner).await.unwrap());
    clean(owner).await;
    assert_eq!(holders(owner).await, ["second"]);

    // A learner that leaves and returns needs no copy.
    let before = state(owner).await.unwrap().revision;
    reach_all_but(hosts, &["alpha"]).await;
    transfer::tick(owner).await.unwrap();
    reach_all_but(hosts, &[]).await;
    transfer::tick(owner).await.unwrap();
    let after = state(owner).await.unwrap();
    assert_eq!((after.revision, after.dirty), (before, None));

    // Losing the voter that holds the copy moves it to the other voter, where it stays.
    reach_all_but(hosts, &["second"]).await;
    transfer::tick(owner).await.unwrap();
    clean(owner).await;
    assert_eq!(holders(owner).await, ["third"]);
    let moved = state(owner).await.unwrap().revision;
    reach_all_but(hosts, &[]).await;
    transfer::tick(owner).await.unwrap();
    let after = state(owner).await.unwrap();
    assert_eq!((after.revision, after.dirty), (moved, None));
    assert_eq!(holders(owner).await, ["third"]);
}

pub(crate) async fn timer_admission(hosts: &BTreeMap<String, Host>) {
    let (_locks, _peers) = full_mesh_voters(hosts).await;
    transfer::tests::timer_admission(&hosts["first"], &[&hosts["second"], &hosts["third"]]).await;
    // The quorum can commit Complete and the subsequent check without
    // waiting for the follower that owns and dispatches this timer.
    lead_from_second(hosts).await;
    let owner = &hosts["first"];
    let _join = owner.bot_services().pool_join.lock().await;
    let mut count = 0;
    owner
        .bot_runtime()
        .claim_bot_timers(owner, &mut || count += 1, &mut |_: &str| ())
        .await
        .unwrap();
    assert_eq!(count, 1);
    let applied = owner
        .control_plane()
        .health_snapshot()
        .await
        .last_applied_index
        .unwrap();
    let confirmed = hosts["second"]
        .control_plane()
        .health_snapshot()
        .await
        .last_applied_index
        .unwrap();
    assert!(
        applied >= confirmed,
        "timer returned at {applied} before fence check {confirmed}"
    );
    assert!(state(owner).await.unwrap().clean.is_some());
}

/// Deterministic proof for the #6470 CI failure on `issue_6135_multivoter_timer_claim_must_have_a_free_seal`:
/// 1. With one voter (`second`) offline and one voter (`third`) online, `claim_bot_timers` legitimately
///    replicates to `third` (explaining why blocking only `second` panicked with `Ok(())` whenever
///    `second` lagged under load), and still blocks while `third`'s incoming gate is held.
/// 2. With all non-owner voters offline in a 3-voter cluster, `claim_bot_timers` refuses (never
///    taking the sole-voter `unprotected_alone` path while `voters.len() == 3`).
pub(crate) async fn timer_admission_with_offline_peers(hosts: &BTreeMap<String, Host>) {
    let (_locks, _peers) = full_mesh_voters(hosts).await;
    let owner = &hosts["first"];
    hosts["second"].control_plane().shutdown().await;
    tokio::time::timeout(Duration::from_secs(10), async {
        while transfer::online(owner).await.contains("second") {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("second dropped from owner online set");

    // Blocking only `third` (the remaining live voter) holds `claim_bot_timers` until unblocked,
    // then seals cleanly to `third` on the {first, third} 2/3 quorum.
    transfer::tests::timer_admission(owner, &[&hosts["third"]]).await;
    let hub = state(owner).await.unwrap();
    assert!(
        hub.clean
            .as_ref()
            .is_some_and(|c| c.receipts.iter().any(|r| r.replica == "third"))
    );

    // Shutting down `third` too leaves no other voter reachable; a 3-voter Hub MUST fail closed
    // and never take the unprotected sole-voter path.
    hosts["third"].control_plane().shutdown().await;
    tokio::time::timeout(Duration::from_secs(10), async {
        while !transfer::online(owner).await.iter().all(|m| m == "first") {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("third dropped from owner online set");
    let mut claims = 0;
    let res = owner
        .bot_runtime()
        .claim_bot_timers(owner, &mut || claims += 1, &mut |_: &str| ())
        .await;
    assert!(
        res.is_err(),
        "3-voter Hub claimed timer with no replica: {res:?}"
    );
    assert_eq!(claims, 0);
}

async fn assert_solo_progress(owner: &Host) {
    let before = state(owner).await.unwrap();
    let writer = transfer::begin(owner).await.unwrap();
    let mut claims = 0;
    for _ in 0..2 {
        transfer::claim_timers(owner, &mut || claims += 1, &mut |reason| {
            panic!("solo timer claim released: {reason}")
        })
        .await
        .unwrap();
        transfer::tick(owner).await.unwrap();
    }
    drop(writer);
    assert_eq!(claims, 2);
    let after = state(owner).await.unwrap();
    assert_eq!(after.revision, before.revision);
    assert_eq!(after.dirty, before.dirty);
}

pub(crate) async fn ineligible_learner(hosts: &BTreeMap<String, Host>) {
    use crate::bot::pool::{NodeRecord, PoolRecord as _};
    let (_locks, _) = join_learners(hosts).await;
    let owner = &hosts["first"];
    // The learner advertises its format asynchronously at startup. Use
    // the persistent worker flag so its ineligibility cannot race that task.
    NodeRecord(node(owner).unwrap())
        .declare_worker("second")
        .await
        .unwrap();
    assert!(
        node(owner)
            .unwrap()
            .read(|s| s.pool_is_worker("second"))
            .await
    );
    assert_eq!(node(owner).unwrap().metrics_view().learners, ["second"]);
    assert_solo_progress(owner).await;
}

pub(crate) async fn prune_forgotten(hosts: &BTreeMap<String, Host>) {
    let (_locks, _) = join_learners(hosts).await;
    let _peers = connect_learner(hosts);
    let owner = &hosts["first"];
    let n = node(owner).unwrap();
    assert_eq!(clean(owner).await.replica, "second");
    assert_eq!(n.metrics_view().learners, ["second"]);
    let cp = owner.control_plane();
    let mut history = PruneHistory::new();
    prune_learners(&cp, &mut history, |_| Some(true)).await;
    assert_eq!(n.metrics_view().learners, ["second"]);
    // Even an absent binding cannot evict a learner that has matched.
    tokio::time::pause();
    prune_learners(&cp, &mut history, |_| Some(false)).await;
    tokio::time::advance(LEARNER_GRACE).await;
    prune_learners(&cp, &mut history, |_| Some(false)).await;
    tokio::time::resume();
    assert_eq!(n.metrics_view().learners, ["second"]);
    let changes = cp.watch_membership();
    cp.remove_learner("second").await.unwrap();
    assert!(changes.has_changed().unwrap());
    assert!(n.metrics_view().learners.is_empty());
    let hub = state(owner).await.unwrap();
    assert!(hub.clean.is_none() && hub.dirty.is_none());
    assert_solo_progress(owner).await;
}

pub(crate) async fn offline_timers(hosts: &BTreeMap<String, Host>) {
    let (_locks, _) = join_learners(hosts).await;
    let _peers = connect_learner(hosts);
    let owner = &hosts["first"];
    let before = clean(owner).await;
    let cp = owner.control_plane();
    cp.detach_transport();
    tokio::time::timeout(Duration::from_secs(10), async {
        while transfer::online(owner).await.contains("second") {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let writer = transfer::begin(owner).await.unwrap();
    let mut claims = 0;
    transfer::claim_timers(owner, &mut || claims += 1, &mut |reason| {
        panic!("unprotected timer claim released: {reason}")
    })
    .await
    .unwrap();
    assert_eq!(claims, 1);
    assert!(
        state(owner)
            .await
            .unwrap()
            .dirty
            .unwrap()
            .replicas
            .is_empty()
    );
    assert!(connectors::test_confirmation(owner).is_err());
    drop(writer);
    cp.attach_transport(
        Arc::new(Route {
            sender: "first".into(),
            remotes: vec![Arc::downgrade(&hosts["second"].control_plane())],
        }),
        None,
    );
    let after = clean(owner).await;
    assert_eq!(after.replica, "second");
    assert!(after.revision > before.revision);
}

pub(crate) async fn remove_last(hosts: &BTreeMap<String, Host>, dirty: bool) {
    let (_locks, _) = join_learners(hosts).await;
    let _peers = connect_learner(hosts);
    let owner = &hosts["first"];
    let _ = clean(owner).await;
    if dirty {
        drop(transfer::begin(owner).await.unwrap());
        assert!(
            !state(owner)
                .await
                .unwrap()
                .dirty
                .unwrap()
                .replicas
                .is_empty()
        );
    }
    owner
        .control_plane()
        .remove_learner("second")
        .await
        .unwrap();
    let hub = state(owner).await.unwrap();
    assert!(hub.clean.is_none());
    assert_eq!(
        hub.dirty.is_some(),
        dirty,
        "clean removal created dirty revision"
    );
    if dirty {
        assert!(hub.dirty.unwrap().replicas.is_empty());
    }
}

pub(crate) async fn solo_ack(owner: &Host) {
    connectors::test_confirmation(owner).expect("solo channel acknowledgment");
    transfer::flush(owner).await.expect("explicit solo flush");
}

async fn stranded(owner: &Host, formatted: bool) -> Assignment {
    let n = node(owner).unwrap();
    let assignment = Assignment {
        mesh: "fixture".into(),
        founder: "first".into(),
        origin: "first".into(),
        cluster: n.lineage().id.clone(),
        operation: uuid::Uuid::new_v4().to_string(),
    };
    let id = ControlPlaneHandle::auto_node_id(&n.lineage().id, "lost");
    propose(
        &n,
        HubCommand::Assign {
            generation: 1,
            digest: assignment.digest().unwrap(),
        },
    )
    .await
    .unwrap();
    propose(
        &n,
        HubCommand::Reserve {
            generation: 1,
            machine: "lost".into(),
            candidate: id,
        },
    )
    .await
    .unwrap();
    // Crash after commit, before the handle can finish its join task.
    let wait = n.raft().wait(Some(Duration::from_secs(5)));
    tokio::select! {
        result = n.add_learner(id, "lost") => panic!("unexpected result {result:?}"),
        result = wait.metrics(
            |m| m.committed_membership_config.membership().get_node(&id).is_some(),
            "admission",
        ) => { result.unwrap(); }
    }
    if formatted {
        n.propose(goat2_control::state::Command::DesiredSet {
            key: goat2_control::state::entry_format_key(id),
            spec_json: "4".into(),
            expected: None,
        })
        .await
        .unwrap();
        assert_eq!(n.read(|s| s.entry_format_of(id)).await, 4);
    }
    assignment
}

pub(crate) async fn check_prune(
    owner: &Host,
    binding: Option<bool>,
    formatted: bool,
    delayed: bool,
) {
    let _lock = owner.bot_services().auto_hub.transitions.lock().await;
    stranded(owner, formatted).await;
    let n = node(owner).unwrap();
    let cp = owner.control_plane();
    let mut history = PruneHistory::new();
    tokio::time::pause();
    prune_learners(&cp, &mut history, |_| binding).await;
    assert_eq!(n.metrics_view().learners, ["lost"], "evicted without grace");
    tokio::time::advance(LEARNER_GRACE - Duration::from_secs(1)).await;
    if delayed {
        // Simulate evidence from an earlier term. The current leader must
        // restart its timer even if it observes the same missing binding.
        history = history
            .into_iter()
            .map(|(mut key, time)| {
                key.term -= 1;
                (key, time)
            })
            .collect();
        prune_learners(&cp, &mut history, |_| binding).await;
        tokio::time::advance(Duration::from_secs(2)).await;
        prune_learners(&cp, &mut history, |_| binding).await;
        assert_eq!(n.metrics_view().learners, ["lost"]);
        prune_learners(&cp, &mut history, |_| Some(true)).await;
        tokio::time::advance(LEARNER_GRACE).await;
    }
    tokio::time::advance(Duration::from_secs(2)).await;
    prune_learners(&cp, &mut history, |_| {
        if delayed { Some(true) } else { binding }
    })
    .await;
    tokio::time::resume();
    if delayed || binding.is_none() {
        assert_eq!(n.metrics_view().learners, ["lost"]);
    } else {
        assert!(
            n.metrics_view().learners.is_empty(),
            "stranded learner survived grace"
        );
    }
}

pub(crate) async fn rejoin_after_prune(hosts: &BTreeMap<String, Host>) {
    let owner = &hosts["first"];
    let lost = &hosts["lost"];
    let leader_guard = owner.bot_services().auto_hub.transitions.lock().await;
    let _joining = lost.bot_services().auto_hub.transitions.lock().await;
    let record = stranded(owner, false).await;
    let leader = node(owner).unwrap();
    let id = ControlPlaneHandle::auto_node_id(&record.cluster, "lost");
    for (name, h) in hosts {
        std::fs::write(
            h.options()
                .data_dir
                .join(goat2_host_core::bot::runtime::ASSIGNMENT),
            serde_json::to_vec(&record).unwrap(),
        )
        .unwrap();
        h.control_plane().attach_transport(
            Arc::new(Route {
                sender: name.clone(),
                remotes: hosts
                    .values()
                    .map(|other| Arc::downgrade(&other.control_plane()))
                    .collect(),
            }),
            None,
        );
    }
    let mut history = PruneHistory::new();
    tokio::time::pause();
    prune_learners(&owner.control_plane(), &mut history, |_| Some(true)).await;
    tokio::time::advance(LEARNER_GRACE).await;
    prune_learners(&owner.control_plane(), &mut history, |_| Some(true)).await;
    tokio::time::resume();
    assert!(leader.metrics_view().learners.is_empty());
    lost.control_plane()
        .adopt_learner(
            &record.cluster,
            id,
            ClusterPeerConfig::new(leader.id(), "first").with_pen_node_id("first"),
        )
        .await
        .unwrap();
    assert!(member(&node(lost).unwrap(), "lost", &record.cluster).is_err());
    let peers = Arc::new(hosts.clone());
    let mesh = TestMesh {
        me: "lost".into(),
        peers: Arc::downgrade(&peers),
    }
    .mesh()
    .unwrap();
    drop(leader_guard);
    formation::sync(lost, &mesh).await.unwrap();
    assert_eq!(leader.metrics_view().learners, ["lost"]);
    assert!(member(&node(lost).unwrap(), "lost", &record.cluster).is_ok());
}

pub(crate) async fn rebind_during_prune(owner: &Host) {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let _guard = owner.bot_services().auto_hub.transitions.lock().await;
    stranded(owner, true).await;
    let cp = owner.control_plane();
    let mut history = PruneHistory::new();
    tokio::time::pause();
    prune_learners(&cp, &mut history, |_| Some(false)).await;
    tokio::time::advance(LEARNER_GRACE).await;
    // Unbound at observation and immediately before the call. A new
    // binding is visible when the removal acquires the membership gate.
    let observations = AtomicUsize::new(0);
    prune_learners(&cp, &mut history, |_| {
        Some(observations.fetch_add(1, Ordering::SeqCst) >= 2)
    })
    .await;
    tokio::time::resume();
    assert_eq!(
        node(owner).unwrap().metrics_view().learners,
        ["lost"],
        "evicted after rebind"
    );
}

/// [Route] that counts the requests this host writes to each peer. The line starts with the 48 byte preface of an
/// automatic cluster, then every request is its length and its body (goat2_control::wire).
struct CountedRoute {
    route: Route,
    sent: Arc<std::sync::Mutex<BTreeMap<u64, u64>>>,
}

impl crate::control_plane::RaftDialer for CountedRoute {
    fn dial(&self, target: u64, addr: &str) -> crate::control_plane::RaftDialFuture {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let dialed = self.route.dial(target, addr);
        let sent = self.sent.clone();
        Box::pin(async move {
            let (mut answers, mut peer) = tokio::io::split(dialed.await?);
            let (near, far) = tokio::io::duplex(256 * 1024);
            let (mut requests, mut host) = tokio::io::split(far);
            tokio::spawn(async move {
                let forward = async {
                    let mut preface = [0; 48];
                    requests.read_exact(&mut preface).await?;
                    peer.write_all(&preface).await?;
                    loop {
                        let len = requests.read_u32().await?;
                        let mut body = vec![0; len as usize];
                        requests.read_exact(&mut body).await?;
                        // Before the peer has it, so whoever sees the answer sees the count too.
                        *sent.lock().unwrap().entry(target).or_default() += 1;
                        peer.write_u32(len).await?;
                        peer.write_all(&body).await?;
                    }
                };
                let _: std::io::Result<()> = forward.await;
                let _ = peer.shutdown().await;
            });
            tokio::spawn(async move {
                let _ = tokio::io::copy(&mut answers, &mut host).await;
                let _ = host.shutdown().await;
            });
            Ok(Box::pin(near) as crate::control_plane::BoxedRaftStream)
        })
    }
}

/// A whole pass of an idle leader sends no heartbeat of its own. During a measurement the regular heartbeats are off,
/// what else writes on a clock of its own (the lease keeper, proactive) is held or off, and nothing is left to
/// replicate. The leader then sends its peers what this test asks for and what a pass adds. A machine that stalls for
/// longer than the leader's quorum or a request may take ends the measurement, and a new one starts: no assertion
/// depends on the time.
pub(crate) async fn idle_passes_send_no_heartbeats(hosts: &BTreeMap<String, Host>) {
    let (_locks, _peers) = full_mesh_voters_default(hosts).await;
    let owner = &hosts["first"];
    owner
        .settings_store()
        .update(|s| s.proactive_bot.enabled = false)
        .unwrap();
    let n = node(owner).unwrap();
    let sent = Arc::new(std::sync::Mutex::new(BTreeMap::new()));
    owner.control_plane().attach_transport(
        Arc::new(CountedRoute {
            route: Route {
                sender: "first".into(),
                remotes: hosts
                    .values()
                    .map(|h| Arc::downgrade(&h.control_plane()))
                    .collect(),
            },
            sent: sent.clone(),
        }),
        None,
    );
    let followers = ["second", "third"].map(|name| node(&hosts[name]).unwrap());
    for follower in &followers {
        follower.raft().runtime_config().elect(false);
    }
    let last_log = async || {
        let metrics = n.raft().wait(None).metrics(|_| true, "log").await.unwrap();
        metrics.last_log_index
    };
    // Asks for one heartbeat and waits until both followers answered it and have the whole log. It keeps the leader's
    // quorum fresh, and what was asked for before it has gone out by then. The requests sent so far, or None when an
    // answer was lost.
    let heartbeat = async || {
        let asked = openraft::Instant::now();
        n.raft().trigger().heartbeat().await.unwrap();
        let wait = n.raft().wait(Some(Duration::from_secs(5)));
        let answered = wait.metrics(
            |m| {
                followers.iter().all(|f| {
                    let at = m.heartbeat.as_ref().and_then(|a| a.get(&f.id()));
                    let log = m.replication.as_ref().and_then(|r| r.get(&f.id()));
                    at.cloned().flatten().is_some_and(|at| *at >= asked)
                        && log.cloned().flatten().map(|l| l.index()) >= m.last_log_index
                })
            },
            "both followers answer",
        );
        answered.await.ok()?;
        Some(sent.lock().unwrap().clone())
    };
    let mut previous = None;
    let mut whole_passes = 0;
    let mut measurements = 0;
    let measured = async {
        'measure: while whole_passes < 10 {
            measurements += 1;
            n.raft().runtime_config().heartbeat(true);
            // The first passes may still write.
            loop {
                let before = last_log().await;
                if super::tick(owner, &mut previous).await.is_ok() && last_log().await == before {
                    break;
                }
            }
            let _keeper = owner.bot_services().pool_join.lock().await;
            n.raft().runtime_config().heartbeat(false);
            // Every commit is told to each follower once. Without heartbeats a follower learns of this one that way
            // only, so when both applied it no such message is still to come.
            let write = goat2_control::state::Command::DesiredSet {
                key: format!("test-last-write-{measurements}"),
                spec_json: "{}".into(),
                expected: None,
            };
            let Ok((written, _)) = n.propose(write).await else {
                continue 'measure;
            };
            for follower in &followers {
                let raft = follower.raft();
                let wait = raft.wait(Some(Duration::from_secs(5)));
                let applied = wait.applied_index_at_least(Some(written), "the last write");
                if applied.await.is_err() {
                    continue 'measure;
                }
            }
            let Some(mut expected) = heartbeat().await else {
                continue 'measure;
            };
            assert_eq!(expected.len(), 2, "both lines are counted: {expected:?}");
            while whole_passes < 10 {
                let passed = super::tick(owner, &mut previous).await;
                // A pass that outlived the quorum stopped early or failed for that reason.
                let view = n.metrics_view();
                if !(view.leading && view.quorum_fresh) {
                    continue 'measure;
                }
                passed.unwrap();
                assert_eq!(
                    last_log().await,
                    Some(written),
                    "an idle pass writes nothing"
                );
                let Some(requests) = heartbeat().await else {
                    continue 'measure;
                };
                expected.values_mut().for_each(|count| *count += 1);
                assert_eq!(
                    requests, expected,
                    "a pass sent its peers something of its own"
                );
                whole_passes += 1;
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(180), measured)
        .await
        .expect("ten whole idle passes");
    println!("HUB_PASSES_WITHOUT_A_HEARTBEAT 10, measurements {measurements}");
}
