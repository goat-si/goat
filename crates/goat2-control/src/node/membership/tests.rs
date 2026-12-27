use super::*;
use crate::disk::{ControlDir, DiskLogStore};
use crate::transport::TransportError;
use std::sync::Mutex;
use std::time::Duration;

#[derive(Default)]
pub(super) struct Network {
    pub(super) nodes: Mutex<BTreeMap<NodeId, Arc<ControlNode>>>,
    revoked: std::sync::atomic::AtomicU64,
    refused: tokio::sync::Notify,
}

impl ControlTransport for Network {
    async fn call(
        &self,
        target: NodeId,
        _: &str,
        request: RaftRequest,
    ) -> Result<RaftResponse, TransportError> {
        let revoked = self.revoked.load(std::sync::atomic::Ordering::SeqCst);
        if revoked != 0 && (target == revoked || request.sender() == revoked) {
            self.refused.notify_one();
            return Ok(RaftResponse::Unauthorized);
        }
        let node = self
            .nodes
            .lock()
            .unwrap()
            .get(&target)
            .cloned()
            .ok_or_else(|| TransportError::Unreachable("partition".into()))?;
        Ok(node.handle(request).await)
    }
}

impl Network {
    pub(super) async fn start(self: &Arc<Self>, dir: &ControlDir, id: NodeId) -> Arc<ControlNode> {
        let lineage = LineageId {
            n: 1,
            id: "c31966bf-b92d-43d7-8419-5ad101390c78".into(),
        };
        let state = StateMachineStore::open(dir).unwrap();
        let timings = ControlTimings {
            heartbeat_ms: 100,
            election_min_ms: 400,
            election_max_ms: 750,
        };
        let mut config = NodeConfig::voter(id, lineage, timings);
        config.authorizer = Some(Arc::new(|from, access| {
            from == 1 && access == ControlAccess::BootstrapReplication
        }));
        let node = Arc::new(
            ControlNode::start(
                config,
                self.clone(),
                DiskLogStore::open(dir).unwrap(),
                state,
                system_clock(),
            )
            .await
            .unwrap(),
        );
        self.connect(&node);
        node
    }

    pub(super) fn connect(&self, node: &Arc<ControlNode>) {
        self.nodes.lock().unwrap().insert(node.id(), node.clone());
    }

    pub(super) fn disconnect(&self, id: NodeId) {
        self.nodes.lock().unwrap().remove(&id);
    }
}

pub(super) async fn retry<T>(mut f: impl AsyncFnMut() -> Result<T, ProposeError>) -> T {
    tokio::time::timeout(Duration::from_secs(10), async {
        let mut tick = tokio::time::interval(Duration::from_millis(30));
        loop {
            tick.tick().await;
            if let Ok(value) = f().await {
                return value;
            }
        }
    })
    .await
    .expect("replica did not converge")
}

pub(super) async fn fleet(network: &Arc<Network>, dirs: &[ControlDir; 3]) -> [Arc<ControlNode>; 3] {
    let a = network.start(&dirs[0], 1).await;
    let b = network.start(&dirs[1], 2).await;
    let c = network.start(&dirs[2], 3).await;
    a.initialize(BTreeMap::from([(1, BasicNode::new("A"))]))
        .await
        .unwrap();
    retry(async || a.record_entry_format().await).await;
    retry(async || a.add_learner(2, "B").await).await;
    retry(async || a.add_learner(3, "C").await).await;
    [a, b, c]
}

pub(super) async fn shutdown(network: &Network, nodes: [Arc<ControlNode>; 3]) {
    network.nodes.lock().unwrap().clear();
    for node in nodes {
        node.shutdown().await;
    }
}

#[tokio::test]
async fn auto_voters_cannot_bypass_joint_barrier_with_manual_api() {
    let data = tempfile::tempdir().unwrap();
    let dirs = ["A", "B", "C"].map(|name| ControlDir::open(&data.path().join(name)).unwrap());
    let network = Arc::new(Network::default());
    let [a, b, c] = fleet(&network, &dirs).await;
    retry(async || b.record_entry_format().await).await;
    retry(async || c.record_entry_format().await).await;
    network.disconnect(3);
    let result = a.set_voters([1, 2, 3].into()).await;
    let uniform = a.metrics_view().voters;
    shutdown(&network, [a, b, c]).await;
    assert!(
        result.is_err(),
        "manual path promoted {uniform:?} while C missed joint"
    );
}

/// C missed joint, then missed uniform. Its persisted joint vote must still let B lead.
#[tokio::test]
async fn joint_survives_restart_and_final_lag_after_leader_loss() {
    let data = tempfile::tempdir().unwrap();
    let dirs = ["A", "B", "C"].map(|name| ControlDir::open(&data.path().join(name)).unwrap());
    let network = Arc::new(Network::default());
    let [a, b, c] = fleet(&network, &dirs).await;
    let voters = || [1, 2, 3].into();
    retry(async || b.record_entry_format().await).await;
    assert!(matches!(
        a.auto_begin_voters(voters()).await,
        Err(ProposeError::FormatNotReady { node: 3, .. })
    ));
    assert!(a.auto_resume_voters().await.unwrap().is_none());
    assert!(a.auto_begin_voters([1, 2].into()).await.is_err());
    assert!(a.auto_begin_voters([1, 2, 4].into()).await.is_err());
    retry(async || c.record_entry_format().await).await;
    network.disconnect(3);
    let pending = a.auto_begin_voters(voters()).await.unwrap().unwrap();
    assert_eq!(
        pending.keys().map(String::as_str).collect::<Vec<_>>(),
        ["B", "C"]
    );
    assert!(a.auto_begin_voters([2].into()).await.is_err());
    assert!(a.add_learner(4, "D").await.is_err());
    assert!(a.remove_learner(2).await.is_err(), "joint voter");
    let ack_b = retry(async || b.auto_ack_voters("A", &pending["B"]).await).await;
    assert!(c.auto_ack_voters("A", &pending["C"]).await.is_err());
    assert!(b.auto_ack_voters("C", &pending["B"]).await.is_err());
    assert!(b.auto_ack_voters("A", &pending["C"]).await.is_err());
    assert!(
        a.auto_finish_voters(BTreeMap::from([("B".into(), ack_b.clone())]))
            .await
            .is_err()
    );
    assert!(
        a.auto_finish_voters(BTreeMap::from([
            ("B".into(), ack_b.clone()),
            ("C".into(), ack_b.clone())
        ]))
        .await
        .is_err()
    );
    assert_eq!(a.auto_resume_voters().await.unwrap(), Some(pending.clone()));
    network.connect(&c);
    let ack_c = retry(async || c.auto_ack_voters("A", &pending["C"]).await).await;
    let old = BTreeMap::from([("B".into(), ack_b), ("C".into(), ack_c)]);
    // A restarts on disk in joint configuration. Receipts from the old term expire.
    b.raft.runtime_config().elect(false);
    c.raft.runtime_config().elect(false);
    network.disconnect(1);
    a.shutdown().await;
    drop(a);
    let a = network.start(&dirs[0], 1).await;
    let renewed = retry(async || a.auto_resume_voters().await).await.unwrap();
    assert_ne!(renewed, pending);
    assert!(a.auto_finish_voters(old).await.is_err());
    let ack_b = retry(async || b.auto_ack_voters("A", &renewed["B"]).await).await;
    let ack_c = retry(async || c.auto_ack_voters("A", &renewed["C"]).await).await;
    use openraft::storage::RaftStateMachine;
    let (_, persisted) = StateMachineStore::open(&dirs[2])
        .unwrap()
        .applied_state()
        .await
        .unwrap();
    assert_eq!(
        persisted.membership().get_joint_config(),
        &vec![[1].into(), voters()]
    );
    assert_eq!(
        persisted.log_id(),
        a.raft.metrics().borrow_watched().membership_config.log_id()
    );
    network.disconnect(3);
    a.auto_finish_voters(BTreeMap::from([("B".into(), ack_b), ("C".into(), ack_c)]))
        .await
        .unwrap();
    assert_eq!(
        c.raft
            .metrics()
            .borrow_watched()
            .membership_config
            .membership()
            .get_joint_config()
            .len(),
        2
    );
    network.disconnect(1);
    a.shutdown().await;
    // A revoked route cannot carry votes, even though C still has a joint voter binding.
    network
        .revoked
        .store(3, std::sync::atomic::Ordering::SeqCst);
    network.connect(&c);
    b.raft.runtime_config().elect(true);
    tokio::time::timeout(Duration::from_secs(10), network.refused.notified())
        .await
        .unwrap();
    assert!(b.auto_resume_voters().await.is_err());
    assert!(!b.metrics_view().leading);
    network
        .revoked
        .store(0, std::sync::atomic::Ordering::SeqCst);
    c.raft.runtime_config().elect(true);
    let (index, response) = retry(async || {
        b.propose(Command::DesiredSet {
            key: "proof".into(),
            spec_json: "true".into(),
            expected: None,
        })
        .await
    })
    .await;
    assert!(matches!(response, Response::Desired { .. }));
    assert!(b.auto_resume_voters().await.unwrap().is_none());
    assert!(b.auto_begin_voters(voters()).await.unwrap().is_none());
    c.raft
        .wait(Some(Duration::from_secs(10)))
        .applied_index_at_least(Some(index), "C caught up")
        .await
        .unwrap();
    assert_eq!(
        c.raft
            .metrics()
            .borrow_watched()
            .membership_config
            .membership()
            .get_joint_config(),
        &vec![voters()]
    );
    assert!(c.read(|s| s.desired.contains_key("proof")).await);
    shutdown(&network, [a, b, c]).await;
}

async fn interrupt_after_intent(a: &Arc<ControlNode>, voters: std::collections::BTreeSet<NodeId>) {
    let reached = Arc::new(tokio::sync::Notify::new());
    *a.gate_pause.lock().unwrap() = Some(GatePause {
        step: GateStep::VotersChecked,
        reached: reached.clone(),
        resume: Arc::default(),
    });
    let start = tokio::spawn({
        let a = a.clone();
        async move { a.auto_begin_voters(voters).await }
    });
    tokio::time::timeout(Duration::from_secs(10), reached.notified())
        .await
        .unwrap();
    assert_eq!(a.metrics_view().voters, ["A"]);
    start.abort();
    assert!(start.await.unwrap_err().is_cancelled());
}

#[tokio::test]
async fn lost_begin_after_committed_intent_resumes_without_new_request() {
    let data = tempfile::tempdir().unwrap();
    let dirs = ["A", "B", "C"].map(|name| ControlDir::open(&data.path().join(name)).unwrap());
    let network = Arc::new(Network::default());
    let [a, b, c] = fleet(&network, &dirs).await;
    retry(async || b.record_entry_format().await).await;
    retry(async || c.record_entry_format().await).await;
    assert!(a.add_learner(2, "C").await.is_err());
    assert!(a.add_learner(4, "B").await.is_err());
    assert!(a.auto_begin_voters([2].into()).await.is_err());
    interrupt_after_intent(&a, [1, 2, 3].into()).await;
    assert!(a.remove_learner(2).await.is_err(), "pending promotion");
    assert!(a.add_learner(4, "D").await.is_err());
    assert!(a.auto_finish_voters(BTreeMap::new()).await.is_err());
    let pending = a.auto_resume_voters().await.unwrap().unwrap();
    assert_eq!(
        pending.keys().map(String::as_str).collect::<Vec<_>>(),
        ["B", "C"]
    );
    assert_eq!(
        a.auto_begin_voters([1, 2, 3].into()).await.unwrap(),
        Some(pending)
    );
    shutdown(&network, [a, b, c]).await;
}

/// New voters are named and applied, but one of them does not answer the Hub's handshake, so the
/// change stays open. The Hub's owner must be able to renew its lease meanwhile: without it every
/// message to its bots is refused until that computer answers.
#[tokio::test]
async fn an_open_voter_change_does_not_stop_the_owners_lease() {
    use crate::state::HubCommand;
    let data = tempfile::tempdir().unwrap();
    let dirs = ["A", "B", "C"].map(|name| ControlDir::open(&data.path().join(name)).unwrap());
    let network = Arc::new(Network::default());
    let [a, b, c] = fleet(&network, &dirs).await;
    retry(async || b.record_entry_format().await).await;
    retry(async || c.record_entry_format().await).await;
    for command in [
        Command::SetHome {
            machine: "A".into(),
        },
        Command::PoolMainClaim {
            machine: "A".into(),
            node: 1,
            bot_id: "goat".into(),
        },
        HubCommand::Initialize {
            owner: "A".into(),
            node: 1,
            roster: BTreeMap::from([("A/goat".into(), "goat".into())]),
        }
        .into(),
    ] {
        a.propose(command).await.unwrap();
    }
    let renew = async || {
        a.propose(Command::PoolBrainAcquire {
            machine: "A".into(),
            node: 1,
            ttl_ms: 120_000,
            wall_ms: a.now_ms(),
            waited_ms: 0,
        })
        .await
    };
    let granted = |answer: Response| match answer {
        Response::PoolBrain {
            granted: true,
            lease,
        } => lease.fence,
        other => panic!("not granted: {other:?}"),
    };
    let fence = granted(renew().await.unwrap().1);

    let pending = a.auto_begin_voters([1, 2, 3].into()).await.unwrap();
    assert!(pending.is_some(), "the change waits for acknowledgments");
    assert!(a.auto_has_pending_voters().await);
    let renewed = renew().await.expect("lease renewal during the change");
    assert_eq!(granted(renewed.1), fence);
    assert!(a.check_brain_fence("A", fence, 5_000).await.unwrap().live);

    // Both halves of the change must still agree: with B and C gone nothing is confirmed.
    network.disconnect(2);
    network.disconnect(3);
    assert!(a.check_brain_fence("A", fence, 5_000).await.is_err());
    shutdown(&network, [a, b, c]).await;
}

#[tokio::test]
async fn prepared_replacement_keeps_former_voter_and_other_learner() {
    use crate::state::{HubCommand, HubTransfer};
    let data = tempfile::tempdir().unwrap();
    let dirs = ["A", "B", "C"].map(|name| ControlDir::open(&data.path().join(name)).unwrap());
    let network = Arc::new(Network::default());
    let [a, b, c] = fleet(&network, &dirs).await;
    retry(async || b.record_entry_format().await).await;
    assert!(a.auto_begin_voters([2].into()).await.is_err());
    assert_eq!(
        a.propose(Command::SetHome {
            machine: "A".into()
        })
        .await
        .unwrap()
        .1,
        Response::HomeSet
    );
    assert!(matches!(
        a.propose(Command::PoolMainClaim {
            machine: "A".into(),
            node: 1,
            bot_id: "goat".into()
        })
        .await
        .unwrap()
        .1,
        Response::PoolMain { won: true, .. }
    ));
    for command in [
        HubCommand::Initialize {
            owner: "A".into(),
            node: 1,
            roster: BTreeMap::from([("A/goat".into(), "goat".into())]),
        },
        HubCommand::Prepare {
            transfer: HubTransfer {
                generation: 1,
                roster_revision: 1,
                operation: "replace".into(),
                source: "A".into(),
                target: "B".into(),
                pin: true,
            },
        },
    ] {
        let (_, response) = a.propose(command.into()).await.unwrap();
        assert!(
            matches!(response, Response::HubApplied { .. }),
            "{response:?}"
        );
    }
    assert!(
        a.remove_learner(2).await.is_err(),
        "prepared transfer target"
    );
    interrupt_after_intent(&a, [2].into()).await;
    let (_, response) = a
        .propose(
            HubCommand::Abort {
                generation: 1,
                operation: "replace".into(),
            }
            .into(),
        )
        .await
        .unwrap();
    assert!(matches!(response, Response::HubApplied { .. }));
    assert!(
        a.auto_resume_voters().await.unwrap().is_none(),
        "resumed a cancelled transfer"
    );
    // An aborted pre-joint intent cannot poison later admissions.
    let dir = ControlDir::open(&data.path().join("D")).unwrap();
    let d = network.start(&dir, 4).await;
    for command in [
        HubCommand::Assign {
            generation: 1,
            digest: "a".repeat(64),
        },
        HubCommand::Reserve {
            generation: 1,
            machine: "D".into(),
            candidate: 4,
        },
    ] {
        let (_, response) = a.propose(command.into()).await.unwrap();
        assert!(
            matches!(response, Response::HubApplied { .. }),
            "{response:?}"
        );
    }
    a.add_learner(4, "D").await.unwrap();
    assert!(a.auto_resume_voters().await.unwrap().is_none());
    let (_, response) = a
        .propose(
            HubCommand::Prepare {
                transfer: HubTransfer {
                    generation: 1,
                    roster_revision: 1,
                    operation: "retry".into(),
                    source: "A".into(),
                    target: "B".into(),
                    pin: true,
                },
            }
            .into(),
        )
        .await
        .unwrap();
    assert!(matches!(response, Response::HubApplied { .. }));
    let pending = a.auto_begin_voters([2].into()).await.unwrap().unwrap();
    assert_eq!(pending.len(), 1);
    let ack = retry(async || b.auto_ack_voters("A", &pending["B"]).await).await;
    a.auto_finish_voters(BTreeMap::from([("B".into(), ack)]))
        .await
        .unwrap();
    b.raft
        .wait(Some(Duration::from_secs(10)))
        .metrics(|m| m.state == ServerState::Leader, "B is sole voter")
        .await
        .unwrap();
    assert!(retry(async || b.auto_resume_voters().await).await.is_none());
    let view = b.metrics_view();
    assert_eq!(view.voters, ["B"]);
    assert_eq!(view.learners, ["A", "C", "D"]);
    d.shutdown().await;
    shutdown(&network, [a, b, c]).await;
}

#[tokio::test]
async fn refused_join_6212_rolls_back_and_leader_keeps_committing() {
    let data = tempfile::tempdir().unwrap();
    let dir = ControlDir::open(data.path()).unwrap();
    let network = Arc::new(Network::default());
    let a = network.start(&dir, 1).await;
    a.initialize([(1, BasicNode::new("A"))].into())
        .await
        .unwrap();
    retry(async || a.record_entry_format().await).await;
    network
        .revoked
        .store(2, std::sync::atomic::Ordering::SeqCst);
    let err = tokio::time::timeout(Duration::from_secs(40), a.add_learner(2, "B"))
        .await
        .expect("join exceeded deadline")
        .unwrap_err();
    assert!(
        a.metrics_view().learners.is_empty(),
        "refused learner retained: {err}"
    );
    assert!(err.to_string().contains("rolled back"));
    assert_eq!(
        a.propose(Command::SetHome {
            machine: "A".into()
        })
        .await
        .unwrap()
        .1,
        Response::HomeSet
    );
    network.disconnect(1);
    a.shutdown().await;
}

#[tokio::test]
async fn removal_6212_releases_protected_dirty_and_preserves_voter() {
    use crate::state::{HubCommand, HubDirty};
    let data = tempfile::tempdir().unwrap();
    let dirs = ["A", "B", "C"].map(|name| ControlDir::open(&data.path().join(name)).unwrap());
    let network = Arc::new(Network::default());
    let [a, b, c] = fleet(&network, &dirs).await;
    retry(async || b.record_entry_format().await).await;
    assert!(a.remove_learner(1).await.is_err());
    assert!(a.remove_learner(3).await.unwrap());
    assert!(!a.remove_learner(3).await.unwrap());
    for cmd in [
        Command::SetHome {
            machine: "A".into(),
        },
        Command::PoolMainClaim {
            machine: "A".into(),
            bot_id: "goat".into(),
            node: 1,
        },
        HubCommand::Initialize {
            owner: "A".into(),
            node: 1,
            roster: [("A/goat".into(), "goat".into())].into(),
        }
        .into(),
    ] {
        a.propose(cmd).await.unwrap();
    }
    let Response::PoolBrain {
        lease,
        granted: true,
    } = a
        .propose(Command::PoolBrainAcquire {
            machine: "A".into(),
            node: 1,
            ttl_ms: 15_000,
            wall_ms: a.now_ms(),
            waited_ms: 0,
        })
        .await
        .unwrap()
        .1
    else {
        panic!("missing owner lease")
    };
    let dirty = HubDirty {
        generation: 1,
        previous_revision: 0,
        roster_revision: 1,
        operation: "write".into(),
        fence: lease.fence,
        replicas: ["B".into()].into(),
    };
    let reply = a
        .propose(HubCommand::Dirty { dirty }.into())
        .await
        .unwrap()
        .1;
    assert!(matches!(reply, Response::HubApplied { .. }), "{reply:?}");
    assert!(a.remove_learner(2).await.unwrap());
    let hub = a.read(|s| s.hub.clone().unwrap()).await;
    assert!(
        hub.dirty.as_ref().unwrap().replicas.is_empty(),
        "last replica remains protected"
    );
    assert_eq!(hub.revision, 2);
    assert_eq!(hub.dirty.unwrap().operation, "write");
    assert_eq!(a.metrics_view().voters, ["A"]);
    assert!(a.metrics_view().learners.is_empty());
    assert!(a.check_brain_fence("A", lease.fence, 0).await.unwrap().live);
    shutdown(&network, [a, b, c]).await;
}

#[tokio::test]
async fn retry_6212_retains_lagging_established_learner() {
    let data = tempfile::tempdir().unwrap();
    let dirs = ["A", "B", "C"].map(|name| ControlDir::open(&data.path().join(name)).unwrap());
    let network = Arc::new(Network::default());
    let [a, b, c] = fleet(&network, &dirs).await;
    network.disconnect(2);
    assert!(a.remove_learner(3).await.unwrap());
    assert!(a.add_learner(2, "B").await.is_err());
    assert_eq!(
        a.metrics_view().learners,
        ["B"],
        "removed established learner"
    );
    shutdown(&network, [a, b, c]).await;
}

#[tokio::test]
async fn explicit_voter_demote_shrinks_3_to_1_with_offline_peer_and_repromotes_safely() {
    use crate::state::HubCommand;
    let data = tempfile::tempdir().unwrap();
    let dirs = ["A", "B", "C"].map(|name| ControlDir::open(&data.path().join(name)).unwrap());
    let network = Arc::new(Network::default());
    let [a, b, c] = fleet(&network, &dirs).await;
    retry(async || b.record_entry_format().await).await;
    retry(async || c.record_entry_format().await).await;
    for cmd in [
        Command::SetHome {
            machine: "A".into(),
        },
        Command::PoolMainClaim {
            machine: "A".into(),
            bot_id: "goat".into(),
            node: 1,
        },
        HubCommand::Initialize {
            owner: "A".into(),
            node: 1,
            roster: [("A/goat".into(), "goat".into())].into(),
        }
        .into(),
        HubCommand::Assign {
            generation: 1,
            digest: "a".repeat(64),
        }
        .into(),
    ] {
        a.propose(cmd).await.unwrap();
    }
    for (name, id) in [("B", 2u64), ("C", 3u64)] {
        a.propose(
            HubCommand::Reserve {
                generation: 1,
                machine: name.into(),
                candidate: id,
            }
            .into(),
        )
        .await
        .unwrap();
    }
    // Promote A -> {A, B, C}.
    let pending = a
        .auto_begin_voters([1, 2, 3].into())
        .await
        .unwrap()
        .unwrap();
    let ack_b = retry(async || b.auto_ack_voters("A", &pending["B"]).await).await;
    let ack_c = retry(async || c.auto_ack_voters("A", &pending["C"]).await).await;
    a.auto_finish_voters(BTreeMap::from([("B".into(), ack_b), ("C".into(), ack_c)]))
        .await
        .unwrap();
    assert_eq!(a.metrics_view().voters, ["A", "B", "C"]);

    // Background automatic API still refuses shrinking voters.
    assert!(a.auto_begin_voters([1].into()).await.is_err());
    // Explicit API refuses even counts, non-members, and demoting the active Hub owner.
    assert!(matches!(
        a.auto_begin_explicit_voters([1, 2].into()).await,
        Err(ProposeError::VoterCount(2))
    ));
    assert!(
        a.auto_begin_explicit_voters([1, 2, 4].into())
            .await
            .is_err()
    );
    assert!(a.auto_begin_explicit_voters([2].into()).await.is_err());

    // Simulate sleeping/stopped EC2 VM (C offline) while A + B still hold 2/3 quorum.
    network.disconnect(3);
    let shrink = a
        .auto_begin_explicit_voters([1].into())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(shrink.keys().map(String::as_str).collect::<Vec<_>>(), ["A"]);
    let ack_a = retry(async || a.auto_ack_voters("A", &shrink["A"]).await).await;
    a.auto_finish_voters(BTreeMap::from([("A".into(), ack_a)]))
        .await
        .unwrap();
    assert_eq!(a.metrics_view().voters, ["A"]);
    assert_eq!(a.metrics_view().learners, ["B", "C"]);

    // Now B sleeps too (both sleep-prone peers offline). A keeps 1/1 quorum and commits writes!
    network.disconnect(2);
    let (_, resp) = a
        .propose(Command::DesiredSet {
            key: VOTER_STANDBY_KEY.into(),
            spec_json: encode_voter_standby_machines(&["B".into(), "C".into()].into()).unwrap(),
            expected: None,
        })
        .await
        .unwrap();
    assert!(matches!(resp, Response::Desired { .. }));
    assert_eq!(
        a.read(voter_standby_machines).await,
        std::collections::BTreeSet::from(["B".to_owned(), "C".to_owned()])
    );

    // Reverse promote: bring B & C back online and promote {A, B, C} back cleanly.
    network.connect(&b);
    network.connect(&c);
    let repromote = a
        .auto_begin_explicit_voters([1, 2, 3].into())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        repromote.keys().map(String::as_str).collect::<Vec<_>>(),
        ["B", "C"]
    );
    let ack_b = retry(async || b.auto_ack_voters("A", &repromote["B"]).await).await;
    let ack_c = retry(async || c.auto_ack_voters("A", &repromote["C"]).await).await;
    a.auto_finish_voters(BTreeMap::from([("B".into(), ack_b), ("C".into(), ack_c)]))
        .await
        .unwrap();
    assert_eq!(a.metrics_view().voters, ["A", "B", "C"]);
    assert!(a.metrics_view().learners.is_empty());
    shutdown(&network, [a, b, c]).await;
}
