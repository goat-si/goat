use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::{
    FleetMachine, FleetSnapshot, HostAdmission, HostAvailability, HostDiskPressure, HostPressure,
    HostPressureLevel, HostSample, MachineRef, MachineState, MachineStatus,
};
use goat2_control::voter_standby_machines;

use super::{finish_voters, promote, set_voters};
use crate::bot::HostBots as _;
use crate::bot::auto_hub::tests::{TestMesh, join_learners};
use crate::bot::auto_hub::{node, state, transfer};
use crate::control_plane::{HubOpErrorKind, SetVotersRequest};
use crate::core::Host;

fn fleet_machine(
    id: &str,
    state: MachineState,
    availability: Option<HostAvailability>,
) -> FleetMachine {
    let ts = "2026-12-10T00:00:00Z".to_owned();
    FleetMachine {
        status: MachineStatus {
            machine: MachineRef {
                node_id: id.to_owned(),
                name: id.to_owned(),
            },
            enabled: Some(state != MachineState::GoatOff),
            state,
            link: None,
            path: None,
            direct_route: None,
            last_seen_at: None,
            version: Some("2.0.0".to_owned()),
            hidden: None,
        },
        sample: Some(HostSample {
            cpu_percent: 10,
            load_per_core: Some(0.2),
            memory_used_bytes: 1_000,
            memory_total_bytes: 10_000,
            max_threads: Some(8),
            heavy_slots: 0,
            pressure: HostPressure {
                level: HostPressureLevel::Ok,
                hard_hold: None,
                since: ts.clone(),
                reasons: Vec::new(),
                load_per_core: Some(0.2),
                event_loop_delay_ms: None,
            },
            disk: HostDiskPressure {
                available_bytes: 50_000_000_000,
                total_bytes: 100_000_000_000,
                level: HostPressureLevel::Ok,
                since: ts,
            },
            admission: HostAdmission {
                running: 0,
                waiting: 0,
                waiting_thread_ids: Vec::new(),
                max_runs: Some(8),
            },
            folders_not_responding: Vec::new(),
            availability,
            top_agents: Vec::new(),
            offload_plan: None,
        }),
        cached: None,
        work: None,
        live_heads: None,
        pen_node_id: None,
    }
}

fn set_fleet(host: &Host, machines: Vec<FleetMachine>) {
    *host.bot_services().auto_hub.test_fleet.lock().unwrap() = Some(FleetSnapshot {
        machines,
        alerts: Vec::new(),
        relay: None,
        control_plane: None,
        home: None,
    });
}

/// These machines answer, the others are switched off, and the Hub may move to any of them but its
/// owner.
pub(in crate::bot::auto_hub) fn set_fleet_online(host: &Host, online: &[&str], owner: &str) {
    let machines = online
        .iter()
        .map(|id| fleet_machine(id, MachineState::Online, None))
        .collect();
    set_fleet(host, machines);
    let targets: Vec<_> = online.iter().filter(|id| **id != owner).collect();
    let mut fleet = host.bot_services().auto_hub.test_fleet.lock().unwrap();
    fleet.as_mut().unwrap().control_plane = serde_json::from_value(serde_json::json!({
        "state": "healthy", "voterNodeIds": [], "switchableNodeIds": targets,
    }))
    .unwrap();
}

async fn wait_caught_up(owner: &Host, peers: &[&str]) {
    let n = node(owner).unwrap();
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let Some(st) = n.status().await
                && peers.iter().all(|p| {
                    st.members
                        .iter()
                        .any(|m| m.machine == *p && m.caught_up == Some(true))
                })
            {
                return;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("learners caught up");
}

/// End-to-end proof for #6394:
/// (a) `sleeps` and `learning` learners are never auto-enrolled as Raft voters;
/// (b) 2 `always_on` learners auto-promote `1 -> 3`;
/// (c) explicit demote `3 -> 1` works while one voter is offline, records standby pins so
///     `promote` never re-enrolls them, and preserves quorum + timer writes when all standbys sleep;
/// (d) reverse promote `1 -> 3` clears standby pins and restores 3-voter HA;
/// (e) invalid transitions (even count, demoting Home, missing `confirm_shrink`) are rejected.
pub(crate) async fn issue_6394_voter_policy_demote_and_repromote(hosts: &BTreeMap<String, Host>) {
    let (locks, _) = join_learners(hosts).await;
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
    let owner = &hosts["first"];
    let n = node(owner).unwrap();
    wait_caught_up(owner, &["second", "third"]).await;

    // 1. Sleep-prone / learning machines are NEVER auto-promoted.
    set_fleet(
        owner,
        vec![
            fleet_machine(
                "first",
                MachineState::Online,
                Some(HostAvailability::Learning),
            ),
            fleet_machine(
                "second",
                MachineState::Online,
                Some(HostAvailability::Sleeps),
            ),
            fleet_machine(
                "third",
                MachineState::Online,
                Some(HostAvailability::Sleeps),
            ),
        ],
    );
    let hub = state(owner).await.unwrap();
    promote(owner, &n, &hub).await.unwrap();
    assert_eq!(n.metrics_view().voters, ["first"]);
    assert_eq!(n.metrics_view().learners, ["second", "third"]);

    // One learning + one always_on is still insufficient for 3-voter auto-enrollment.
    set_fleet(
        owner,
        vec![
            fleet_machine(
                "first",
                MachineState::Online,
                Some(HostAvailability::Learning),
            ),
            fleet_machine(
                "second",
                MachineState::Online,
                Some(HostAvailability::Learning),
            ),
            fleet_machine(
                "third",
                MachineState::Online,
                Some(HostAvailability::AlwaysOn),
            ),
        ],
    );
    promote(owner, &n, &hub).await.unwrap();
    assert_eq!(n.metrics_view().voters, ["first"]);

    // 2. Two proven always_on learners auto-promote 1 -> 3.
    set_fleet(
        owner,
        vec![
            fleet_machine(
                "first",
                MachineState::Online,
                Some(HostAvailability::AlwaysOn),
            ),
            fleet_machine(
                "second",
                MachineState::Online,
                Some(HostAvailability::AlwaysOn),
            ),
            fleet_machine(
                "third",
                MachineState::Online,
                Some(HostAvailability::AlwaysOn),
            ),
        ],
    );
    promote(owner, &n, &hub).await.unwrap();
    assert_eq!(n.metrics_view().voters, ["first", "second", "third"]);
    assert!(n.metrics_view().learners.is_empty());

    // Release coordinator locks so `set_voters` can acquire `transitions`.
    drop(locks);

    // 3. Invalid transitions are rejected.
    let err = set_voters(
        owner,
        SetVotersRequest {
            voter_node_ids: vec!["first".into(), "second".into()],
            confirm_shrink: true,
        },
    )
    .await
    .unwrap_err();
    assert_eq!(err.reason, "invalid_voter_count");

    let err = set_voters(
        owner,
        SetVotersRequest {
            voter_node_ids: vec!["second".into()],
            confirm_shrink: true,
        },
    )
    .await
    .unwrap_err();
    assert_eq!(err.reason, "cannot_demote_home");

    let err = set_voters(
        owner,
        SetVotersRequest {
            voter_node_ids: vec!["first".into()],
            confirm_shrink: false,
        },
    )
    .await
    .unwrap_err();
    assert_eq!(err.reason, "confirm_shrink_required");

    // 3b. Follower forwarding preserves structured HubOpErrorKind & reason (P1-2).
    let fwd_even = set_voters(
        &hosts["second"],
        SetVotersRequest {
            voter_node_ids: vec!["first".into(), "second".into()],
            confirm_shrink: false,
        },
    )
    .await
    .unwrap_err();
    assert_eq!(fwd_even.kind, HubOpErrorKind::InvalidRequest);
    assert_eq!(fwd_even.reason, "invalid_voter_count");

    let fwd_shrink = set_voters(
        &hosts["second"],
        SetVotersRequest {
            voter_node_ids: vec!["first".into()],
            confirm_shrink: false,
        },
    )
    .await
    .unwrap_err();
    assert_eq!(fwd_shrink.kind, HubOpErrorKind::FailedPrecondition);
    assert_eq!(fwd_shrink.reason, "confirm_shrink_required");

    // 4. Demote 3 -> 1 while `third` is offline (simulating stopped EC2 VM).
    set_fleet(
        owner,
        vec![
            fleet_machine(
                "first",
                MachineState::Online,
                Some(HostAvailability::AlwaysOn),
            ),
            fleet_machine(
                "second",
                MachineState::Online,
                Some(HostAvailability::Sleeps),
            ),
            fleet_machine(
                "third",
                MachineState::Offline,
                Some(HostAvailability::Sleeps),
            ),
        ],
    );
    hosts["third"].control_plane().detach_transport();
    let outcome = set_voters(
        owner,
        SetVotersRequest {
            voter_node_ids: vec!["first".into()],
            confirm_shrink: true,
        },
    )
    .await
    .unwrap();
    assert!(outcome.changed);
    assert_eq!(outcome.voter_node_ids, vec!["first"]);
    assert_eq!(outcome.learner_node_ids, vec!["second", "third"]);
    assert_eq!(
        n.read(voter_standby_machines).await,
        ["second".to_owned(), "third".to_owned()].into()
    );

    // 5. Even if `second` and `third` are both always_on, standby pins stop auto-re-promotion.
    set_fleet(
        owner,
        vec![
            fleet_machine(
                "first",
                MachineState::Online,
                Some(HostAvailability::AlwaysOn),
            ),
            fleet_machine(
                "second",
                MachineState::Online,
                Some(HostAvailability::AlwaysOn),
            ),
            fleet_machine(
                "third",
                MachineState::Online,
                Some(HostAvailability::AlwaysOn),
            ),
        ],
    );
    let hub = state(owner).await.unwrap();
    promote(owner, &n, &hub).await.unwrap();
    assert_eq!(n.metrics_view().voters, ["first"]);

    // 6. P0-1 regression: start a write and seal OUT to online standby learners, then detach all
    //    non-Hub transports before Clean is acknowledged. `transfer::begin(owner)` must settle
    //    on its own so the online standby learner produces a protected non-empty replica set, and
    //    after all standbys detach sole voter `first` must fence the stale OUT copy via an
    //    unprotected Dirty revision and commit writes + timer claims!
    let _owner_lock = owner.bot_services().auto_hub.transitions.lock().await;
    let guard = transfer::begin(owner).await.unwrap();
    drop(guard);
    let before_seal = state(owner).await.unwrap();
    assert!(
        before_seal
            .dirty
            .as_ref()
            .is_some_and(|d| !d.replicas.is_empty()),
        "expected protected non-empty replica set before interrupt_seal, got {:?}",
        before_seal.dirty
    );
    let rev_before_seal = before_seal.revision;
    transfer::interrupt_seal(owner).await;

    owner.control_plane().detach_transport();
    tokio::time::timeout(Duration::from_secs(10), async {
        while !transfer::online(owner).await.iter().all(|m| m == "first") {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("standby learners dropped from online set");
    let guard_after = transfer::begin(owner).await.unwrap();
    drop(guard_after);
    let hub_after = state(owner).await.unwrap();
    assert!(hub_after.revision > rev_before_seal);
    assert!(
        hub_after
            .dirty
            .as_ref()
            .is_some_and(|d| d.replicas.is_empty())
    );
    let mut timer_claims = 0;
    transfer::claim_timers(owner, &mut || timer_claims += 1, &mut |reason| {
        panic!("1-voter Hub with 2 offline learners failed timer claim: {reason}")
    })
    .await
    .unwrap();
    assert_eq!(timer_claims, 1);
    drop(_owner_lock);

    // 7. Reconnect transport and reverse-promote 1 -> 3 via follower forwarding!
    for (name, host) in hosts {
        host.control_plane().attach_transport(
            Arc::new(ReattachRoute {
                sender: name.clone(),
                remotes: hosts
                    .values()
                    .map(|h| Arc::downgrade(&h.control_plane()))
                    .collect(),
            }),
            None,
        );
    }
    wait_caught_up(owner, &["second", "third"]).await;
    // Worker refusal in set_voters_local (P1-4).
    let (_, w_resp) = n
        .propose(goat2_control::Command::DesiredSet {
            key: goat2_control::state::pool_worker_key("third"),
            spec_json: "1".into(),
            expected: None,
        })
        .await
        .unwrap();
    let goat2_control::Response::Desired { generation: w_gen } = w_resp else {
        panic!("expected Desired response");
    };
    wait_caught_up(owner, &["second", "third"]).await;
    let worker_err = set_voters(
        &hosts["second"],
        SetVotersRequest {
            voter_node_ids: vec!["first".into(), "second".into(), "third".into()],
            confirm_shrink: false,
        },
    )
    .await
    .unwrap_err();
    assert_eq!(worker_err.kind, HubOpErrorKind::FailedPrecondition);
    assert_eq!(worker_err.reason, "worker_ineligible");
    n.propose(goat2_control::Command::DesiredSet {
        key: goat2_control::state::pool_worker_key("third"),
        spec_json: "0".into(),
        expected: Some(w_gen),
    })
    .await
    .unwrap();
    wait_caught_up(owner, &["second", "third"]).await;

    let promoted = set_voters(
        &hosts["second"],
        SetVotersRequest {
            voter_node_ids: vec!["first".into(), "second".into(), "third".into()],
            confirm_shrink: false,
        },
    )
    .await
    .unwrap();
    assert!(promoted.changed);
    assert_eq!(promoted.voter_node_ids, vec!["first", "second", "third"]);
    assert!(promoted.learner_node_ids.is_empty());
    assert!(n.read(voter_standby_machines).await.is_empty());

    // 8. P1-1 regression: resuming a post-joint explicit shrink via auto_resume_voters +
    //    finish_voters durably persists standby pins even if the original caller crashed.
    let _owner_lock = owner.bot_services().auto_hub.transitions.lock().await;
    let _started = n
        .auto_begin_explicit_voters([n.id()].into())
        .await
        .unwrap()
        .unwrap();
    let resumed = n.auto_resume_voters().await.unwrap().unwrap();
    finish_voters(owner, &n, resumed).await.unwrap();
    drop(_owner_lock);
    assert_eq!(n.metrics_view().voters, ["first"]);
    assert_eq!(
        n.read(voter_standby_machines).await,
        std::collections::BTreeSet::from(["second".to_owned(), "third".to_owned()])
    );
}

struct ReattachRoute {
    sender: String,
    remotes: Vec<std::sync::Weak<crate::control_plane::ControlPlaneHandle>>,
}

impl crate::control_plane::RaftDialer for ReattachRoute {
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
