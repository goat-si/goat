//! Class C4 Raft consensus tests for explicit voter shrink/swap, leader self-demotion,
//! pre/post-joint crash recovery, stale pre-joint intent cancellation, and worker/transfer refusal.
use super::auto_view::INTENT_KEY;
use super::tests::{Network, fleet, retry, shutdown};
use super::*;
use crate::disk::ControlDir;
use crate::state::{HubCommand, HubTransfer, pool_worker_key};
use std::collections::BTreeSet;
use std::time::Duration;

async fn init_three_voters(
    network: &Arc<Network>,
    dirs: &[ControlDir; 3],
) -> [Arc<ControlNode>; 3] {
    let [a, b, c] = fleet(network, dirs).await;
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
        HubCommand::Reserve {
            generation: 1,
            machine: "B".into(),
            candidate: 2,
        }
        .into(),
        HubCommand::Reserve {
            generation: 1,
            machine: "C".into(),
            candidate: 3,
        }
        .into(),
    ] {
        a.propose(cmd).await.unwrap();
    }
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
    [a, b, c]
}

async fn wait_leader(node: &Arc<ControlNode>, expected: &str) {
    tokio::time::timeout(Duration::from_secs(10), async {
        let mut tick = tokio::time::interval(Duration::from_millis(30));
        loop {
            tick.tick().await;
            let m = node.metrics_view();
            if m.leader.as_deref() == Some(expected) {
                return;
            }
        }
    })
    .await
    .expect("expected leader elected");
}

#[tokio::test]
async fn explicit_shrink_leader_self_demotion_transfers_quorum_to_hub_owner() {
    let data = tempfile::tempdir().unwrap();
    let dirs = ["A", "B", "C"].map(|name| ControlDir::open(&data.path().join(name)).unwrap());
    let network = Arc::new(Network::default());
    let [a, b, c] = init_three_voters(&network, &dirs).await;

    // Transfer Raft leadership from Hub owner A to non-owner voter B (leader != Hub owner).
    a.raft.trigger().transfer_leader(2).await.unwrap();
    wait_leader(&b, "B").await;
    wait_leader(&a, "B").await;

    // Take C offline while B (leader) + A (Hub owner) hold 2/3 quorum.
    network.disconnect(3);
    let shrink = retry(async || b.auto_begin_explicit_voters([1].into()).await)
        .await
        .unwrap();
    assert_eq!(shrink.keys().map(String::as_str).collect::<Vec<_>>(), ["A"]);
    let delta = b.auto_pending_voter_standby_delta().await.unwrap().unwrap();
    assert_eq!(delta.0, BTreeSet::from(["B".to_owned(), "C".to_owned()]));
    assert_eq!(delta.1, BTreeSet::from(["A".to_owned()]));

    let ack_a = retry(async || a.auto_ack_voters("B", &shrink["A"]).await).await;
    b.auto_finish_voters(BTreeMap::from([("A".into(), ack_a)]))
        .await
        .unwrap();

    // B demoted itself; A must become the sole 1/1 leader and commit writes with B & C offline.
    wait_leader(&a, "A").await;
    network.disconnect(2);
    assert_eq!(a.metrics_view().voters, ["A"]);
    assert_eq!(a.metrics_view().learners, ["B", "C"]);
    let (_, resp) = a
        .propose(Command::DesiredSet {
            key: VOTER_STANDBY_KEY.into(),
            spec_json: encode_voter_standby_machines(&["B".into(), "C".into()].into()).unwrap(),
            expected: None,
        })
        .await
        .unwrap();
    assert!(matches!(resp, Response::Desired { .. }));
    shutdown(&network, [a, b, c]).await;
}

#[tokio::test]
async fn explicit_shrink_crash_recovery_and_pre_joint_invalidation_cancellation() {
    let data = tempfile::tempdir().unwrap();
    let dirs = ["A", "B", "C"].map(|name| ControlDir::open(&data.path().join(name)).unwrap());
    let network = Arc::new(Network::default());
    let [a, b, c] = init_three_voters(&network, &dirs).await;

    // Part 1: Pre-joint crash (intent committed, joint not appended yet).
    let reached = Arc::new(tokio::sync::Notify::new());
    *a.gate_pause.lock().unwrap() = Some(GatePause {
        step: GateStep::VotersChecked,
        reached: reached.clone(),
        resume: Arc::default(),
    });
    let a_bg = a.clone();
    let paused = tokio::spawn(async move { a_bg.auto_begin_explicit_voters([1].into()).await });
    tokio::time::timeout(Duration::from_secs(10), reached.notified())
        .await
        .unwrap();
    paused.abort();
    assert!(paused.await.unwrap_err().is_cancelled());

    // Still uniform {A, B, C}, but intent is durably committed and pending.
    assert!(a.auto_has_pending_voters().await);
    assert_eq!(a.metrics_view().voters, ["A", "B", "C"]);

    // Part 2 (P0-2 + Round 2 P0-1): Before joint is appended, start a Hub transfer A -> B;
    // learner admission stays blocked until auto_resume_voters() durably commits monotonic
    // cancellation, after which Abort does NOT resurrect the shrink, add_learner advances log
    // past intent.base safely, and a different explicit target succeeds.
    let (_, prep) = a
        .propose(
            HubCommand::Prepare {
                transfer: HubTransfer {
                    generation: 1,
                    roster_revision: 1,
                    source: "A".into(),
                    target: "B".into(),
                    operation: "op-transfer-1".into(),
                    pin: false,
                },
            }
            .into(),
        )
        .await
        .unwrap();
    assert!(matches!(prep, Response::HubApplied { .. }), "got {prep:?}");
    // Stale pre-joint intent blocks add_learner until durably cancelled.
    assert!(a.auto_has_pending_voters().await);
    assert!(a.add_learner(4, "D").await.is_err());
    // The Hub's pass looks at the local view first and still finds it.
    assert!(a.auto_resume_pending_voters().await.unwrap().is_none());
    assert!(!a.auto_has_pending_voters().await);
    assert_eq!(a.metrics_view().voters, ["A", "B", "C"]);

    // Explicit voter mutation also refuses while the Hub transfer is active.
    assert!(a.auto_begin_explicit_voters([1].into()).await.is_err());

    // Abort the transfer: the durably cancelled shrink MUST NOT resurrect as a zombie intent!
    let (_, aborted) = a
        .propose(
            HubCommand::Abort {
                generation: 1,
                operation: "op-transfer-1".into(),
            }
            .into(),
        )
        .await
        .unwrap();
    assert!(
        matches!(aborted, Response::HubApplied { .. }),
        "got {aborted:?}"
    );
    assert!(a.auto_resume_voters().await.unwrap().is_none());
    assert!(!a.auto_has_pending_voters().await);

    // Admit learner D (advances membership log past intent.base) — cluster MUST NOT brick!
    let dir_d = ControlDir::open(&data.path().join("D")).unwrap();
    let d = network.start(&dir_d, 4).await;
    a.propose(
        HubCommand::Reserve {
            generation: 1,
            machine: "D".into(),
            candidate: 4,
        }
        .into(),
    )
    .await
    .unwrap();
    retry(async || a.add_learner(4, "D").await).await;
    retry(async || d.record_entry_format().await).await;

    // A DIFFERENT explicit voter target ({A, B, D}) succeeds cleanly after cancellation + add_learner!
    network.disconnect(3);
    let _first_challenges = a
        .auto_begin_explicit_voters([1, 2, 4].into())
        .await
        .unwrap()
        .unwrap();
    // Simulate leader crash after joint append before acks/finish: resume recovers challenges + delta.
    let resumed = a.auto_resume_pending_voters().await.unwrap().unwrap();
    assert_eq!(
        resumed.keys().map(String::as_str).collect::<Vec<_>>(),
        ["A", "B", "D"]
    );
    let delta = a.auto_pending_voter_standby_delta().await.unwrap().unwrap();
    assert_eq!(delta.0, BTreeSet::from(["C".to_owned()]));
    assert_eq!(
        delta.1,
        BTreeSet::from(["A".to_owned(), "B".to_owned(), "D".to_owned()])
    );
    let ack_a = retry(async || a.auto_ack_voters("A", &resumed["A"]).await).await;
    let ack_b = retry(async || b.auto_ack_voters("A", &resumed["B"]).await).await;
    let ack_d = retry(async || d.auto_ack_voters("A", &resumed["D"]).await).await;
    a.auto_finish_voters(BTreeMap::from([
        ("A".into(), ack_a),
        ("B".into(), ack_b),
        ("D".into(), ack_d),
    ]))
    .await
    .unwrap();
    assert_eq!(a.metrics_view().voters, ["A", "B", "D"]);
    assert!(a.read(|s| s.desired.contains_key(INTENT_KEY)).await);
    d.shutdown().await;
    shutdown(&network, [a, b, c]).await;
}

#[tokio::test]
async fn explicit_swap_3_to_3_requires_all_new_voter_acks_and_refuses_workers() {
    let data = tempfile::tempdir().unwrap();
    let dirs = ["A", "B", "C"].map(|name| ControlDir::open(&data.path().join(name)).unwrap());
    let dir_d = ControlDir::open(&data.path().join("D")).unwrap();
    let network = Arc::new(Network::default());
    let [a, b, c] = init_three_voters(&network, &dirs).await;
    let d = network.start(&dir_d, 4).await;
    a.propose(
        HubCommand::Reserve {
            generation: 1,
            machine: "D".into(),
            candidate: 4,
        }
        .into(),
    )
    .await
    .unwrap();
    retry(async || a.add_learner(4, "D").await).await;
    retry(async || d.record_entry_format().await).await;

    // Marking D as a worker causes explicit voter swap {A, B, D} to be refused.
    let (_, w_resp) = a
        .propose(Command::DesiredSet {
            key: pool_worker_key("D"),
            spec_json: "1".into(),
            expected: None,
        })
        .await
        .unwrap();
    let Response::Desired { generation: w_gen } = w_resp else {
        panic!("expected Desired response, got {w_resp:?}");
    };
    assert!(
        a.auto_begin_explicit_voters([1, 2, 4].into())
            .await
            .is_err()
    );

    // Clear worker role and disconnect C; explicit 3 -> 3 swap {A, B, C} -> {A, B, D} must
    // require durable joint acks from ALL of {A, B, D} (not just incoming D).
    a.propose(Command::DesiredSet {
        key: pool_worker_key("D"),
        spec_json: "0".into(),
        expected: Some(w_gen),
    })
    .await
    .unwrap();
    network.disconnect(3);
    let swap = a
        .auto_begin_explicit_voters([1, 2, 4].into())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        swap.keys().map(String::as_str).collect::<Vec<_>>(),
        ["A", "B", "D"]
    );
    let ack_a = retry(async || a.auto_ack_voters("A", &swap["A"]).await).await;
    let ack_b = retry(async || b.auto_ack_voters("A", &swap["B"]).await).await;
    let ack_d = retry(async || d.auto_ack_voters("A", &swap["D"]).await).await;
    // Partial receipts (missing existing voter B) must be refused.
    assert!(
        a.auto_finish_voters(BTreeMap::from([
            ("A".into(), ack_a.clone()),
            ("D".into(), ack_d.clone()),
        ]))
        .await
        .is_err()
    );
    a.auto_finish_voters(BTreeMap::from([
        ("A".into(), ack_a),
        ("B".into(), ack_b),
        ("D".into(), ack_d),
    ]))
    .await
    .unwrap();
    assert_eq!(a.metrics_view().voters, ["A", "B", "D"]);
    assert_eq!(a.metrics_view().learners, ["C"]);
    d.shutdown().await;
    shutdown(&network, [a, b, c]).await;
}

/// A node whose own view cannot tell (here: no record yet) does not take that for "nothing
/// pending": it goes on to the leadership check, whose error the caller sees.
#[tokio::test]
async fn an_unreadable_view_is_not_taken_for_nothing_pending() {
    let data = tempfile::tempdir().unwrap();
    let dir = ControlDir::open(data.path()).unwrap();
    let network = Arc::new(Network::default());
    let blank = network.start(&dir, 1).await;
    assert!(!blank.auto_has_pending_voters().await);
    let resumed = blank.auto_resume_pending_voters().await;
    blank.shutdown().await;
    assert!(resumed.is_err(), "{resumed:?}");
}
