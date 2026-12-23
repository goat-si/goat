use super::*;
use serde_json::{Value, json};

fn machine(id: &str, level: &str, path: Option<&str>) -> Value {
    let since = "2026-12-22T00:00:00Z";
    json!({
        "status": {"machine": {"nodeId": id, "name": format!("{id} name")}, "state": "online", "path": path},
        "sample": {
            "cpuPercent": 10, "memoryUsedBytes": 1, "memoryTotalBytes": 2,
            "loadPerCore": if level == "ok" { 0.1 } else { 3.0 },
            "disk": {"level": "ok", "since": since, "availableBytes": 200u64 << 30, "totalBytes": 400u64 << 30},
            "maxThreads": null, "heavySlots": 0,
            "pressure": {"level": level, "since": since, "reasons": [], "loadPerCore": 0.1, "eventLoopDelayMs": null},
            "admission": {"running": 0, "waiting": 0, "waitingThreadIds": [], "maxRuns": null}
        }
    })
}

fn fleet(machines: &[Value]) -> FleetSnapshot {
    serde_json::from_value(json!({"machines": machines, "alerts": []})).expect("fleet")
}

const READY: OffloadTargetFacts = OffloadTargetFacts {
    drain_state: DrainState::Active,
    provider_ready: true,
};

fn attached(
    machines: &[Value],
    facts: impl Fn(&str) -> Option<OffloadTargetFacts>,
) -> Vec<Option<HostOffloadRecommendation>> {
    let mut snapshot = fleet(machines);
    attach_plans(&mut snapshot, facts, &OffloadPolicy::default());
    snapshot
        .machines
        .into_iter()
        .map(|machine| machine.sample.and_then(|sample| sample.offload_plan))
        .collect()
}

#[test]
fn a_machine_under_pressure_is_offered_a_healthy_ready_peer() {
    let plans = attached(
        &[
            machine("here", "critical", None),
            machine("mini", "ok", Some("direct")),
        ],
        |_| Some(READY),
    );
    let plan = plans[0].as_ref().expect("plan");
    assert_eq!(plan.decision, HostOffloadDecision::Offload);
    assert_eq!(plan.target_node_id.as_deref(), Some("mini"));
    assert_eq!(plan.target_name.as_deref(), Some("mini name"));
    assert_eq!(plan.target_relayed, Some(false));
    assert_eq!(
        (plan.reason.as_str(), plan.eligible_peer_count),
        ("recommended", 1)
    );
    assert!(plans[1].is_none(), "a healthy machine gets no plan");
}

#[test]
fn a_target_without_a_ready_provider_or_without_facts_is_protected() {
    let machines = [
        machine("here", "critical", None),
        machine("relay", "ok", Some("direct")),
    ];
    let relay_only = OffloadTargetFacts {
        provider_ready: false,
        ..READY
    };
    for facts in [Some(relay_only), None] {
        let plan = attached(&machines, |_| facts)[0].clone().expect("plan");
        assert_eq!(plan.decision, HostOffloadDecision::StayLocal);
        assert_eq!(plan.reason, "all_peers_unhealthy");
        assert_eq!(plan.target_node_id, None);
    }
}

#[test]
fn a_draining_critical_cached_hidden_or_switched_off_target_is_never_chosen() {
    let source = machine("here", "critical", None);
    let draining = OffloadTargetFacts {
        drain_state: DrainState::Draining,
        ..READY
    };
    let ok = machine("mini", "ok", None);
    let with = |pointer: &str, value: Value| {
        let mut changed = ok.clone();
        let (parent, key) = pointer.rsplit_once('/').unwrap();
        changed.pointer_mut(parent).unwrap()[key] = value;
        changed
    };
    for (target, facts) in [
        (ok.clone(), draining),
        (machine("mini", "critical", None), READY),
        (with("/cached", json!(true)), READY),
        (with("/status/hidden", json!(true)), READY),
        (with("/status/enabled", json!(false)), READY),
        (with("/status/state", json!("offline")), READY),
        (with("/sample/admission/maxRuns", json!(0)), READY),
        (
            with("/sample/disk/availableBytes", json!(1u64 << 30)),
            READY,
        ),
    ] {
        let plan = attached(&[source.clone(), target.clone()], |_| Some(facts))[0].clone();
        assert_eq!(
            plan.expect("plan").decision,
            HostOffloadDecision::StayLocal,
            "{target}"
        );
    }
}

#[test]
fn a_named_target_is_accepted_or_refused_and_never_swapped() {
    let snapshot = fleet(&[
        machine("here", "critical", None),
        machine("good", "ok", None),
        machine("bad", "critical", None),
    ]);
    let ask = |target| {
        plan(
            &snapshot,
            "here",
            target,
            |_| Some(READY),
            &OffloadPolicy::default(),
        )
        .expect("source has a reading")
    };
    assert_eq!(ask(None).target_host_id(), Some("good"));
    assert_eq!(ask(Some("good")).target_host_id(), Some("good"));
    assert!(!ask(Some("bad")).is_offload());
    assert!(!ask(Some("gone")).is_offload());
    let unknown = plan(
        &snapshot,
        "gone",
        None,
        |_| Some(READY),
        &OffloadPolicy::default(),
    );
    assert!(unknown.is_none());
}

#[test]
fn a_disabled_policy_sends_no_plan_and_clears_a_peers_own() {
    let mut snapshot = fleet(&[
        machine("here", "critical", None),
        machine("mini", "ok", None),
    ]);
    attach_plans(&mut snapshot, |_| Some(READY), &OffloadPolicy::default());
    assert!(
        snapshot.machines[0]
            .sample
            .as_ref()
            .unwrap()
            .offload_plan
            .is_some()
    );
    let off = OffloadPolicy {
        enabled: false,
        ..OffloadPolicy::default()
    };
    attach_plans(&mut snapshot, |_| Some(READY), &off);
    assert!(
        snapshot.machines[0]
            .sample
            .as_ref()
            .unwrap()
            .offload_plan
            .is_none()
    );
}

fn card(change: impl FnOnce(&mut Value)) -> ThreadCard {
    let mut card = json!({
        "id": "t1", "kind": "user", "title": "T", "projectId": null, "botId": null, "parent": null,
        "repositoryKey": "github.com/a/b",
        "engine": {"providerInstanceId": "codex",
            "modelSelection": {"instanceId": "codex", "model": "m"},
            "runtimeMode": "full-access", "cwd": "/repo"},
        "engineRef": null, "status": "running", "needsYou": null, "activeRunId": "r1",
        "latestAnswerExcerpt": "", "children": {"running": 0, "total": 0}, "followUpMode": "steer",
        "archivedAt": null, "updatedAt": "2026-12-22T00:00:00Z", "epoch": "e1", "appliedSeq": 1,
        "cardSeq": 1, "unread": false,
        "workspace": {"mode": "worktree", "root": "/repo", "worktreePath": "/wt/a", "branch": "b", "baseRef": "main", "managed": true,
            "preparation": "ready"}
    });
    change(&mut card);
    serde_json::from_value(card).expect("card")
}

#[test]
fn a_thread_alone_in_its_worktree_can_move_even_while_it_runs() {
    let asked = std::cell::RefCell::new(None);
    let answer = movable(&card(|_| {}), |id, folder| {
        *asked.borrow_mut() = Some((id.as_str().to_owned(), folder.to_owned()));
        false
    });
    assert_eq!(answer, Ok(()));
    assert_eq!(
        asked.into_inner(),
        Some(("t1".to_owned(), "/wt/a".to_owned()))
    );
}

#[test]
fn a_thread_something_else_depends_on_cannot_move() {
    type Change = fn(&mut Value);
    let changes: &[(&str, Change)] = &[
        ("remote", |c| {
            c["machine"] = json!({"nodeId": "m", "name": "M"})
        }),
        ("archived", |c| {
            c["archivedAt"] = json!("2026-12-22T00:00:00Z")
        }),
        ("worker", |c| c["kind"] = json!("worker")),
        ("child", |c| {
            c["parent"] = json!({"threadId": "p", "byItemId": "i"})
        }),
        ("side chat", |c| c["sideChatOf"] = json!("p")),
        ("running child", |c| {
            c["children"] = json!({"running": 1, "total": 1})
        }),
        ("root folder", |c| c["workspace"]["mode"] = json!("root")),
        ("preparing", |c| {
            c["workspace"]["preparation"] = json!("preparing")
        }),
        ("no folder", |c| {
            c["workspace"]["worktreePath"] = json!(null)
        }),
        ("no repository", |c| {
            c.as_object_mut().unwrap().remove("repositoryKey");
        }),
        ("more folders", |c| {
            c["engine"]["additionalWorkspaceRoots"] = json!(["/other"]);
        }),
    ];
    for (name, change) in changes {
        let mut value = serde_json::to_value(card(|_| {})).unwrap();
        change(&mut value);
        let Ok(card) = serde_json::from_value::<ThreadCard>(value) else {
            panic!("{name}: card");
        };
        assert!(movable(&card, |_, _| false).is_err(), "{name}");
    }
    assert!(
        movable(&card(|_| {}), |_, _| true).is_err(),
        "shared folder"
    );
}

#[test]
fn a_machine_that_is_only_busy_gets_a_plan_only_when_it_has_somewhere_to_move() {
    let busy = machine("here", "elevated", None);
    let alone = attached(std::slice::from_ref(&busy), |_| Some(READY));
    assert_eq!(alone[0], None);
    let plan = attached(&[busy, machine("mini", "ok", None)], |_| Some(READY))[0].clone();
    assert_eq!(plan.expect("plan").decision, HostOffloadDecision::Offload);
}

#[test]
fn agents_are_named_for_what_the_person_is_warned_about() {
    let sample = |change: fn(&mut Value)| {
        let mut value = machine("here", "elevated", None);
        change(&mut value["sample"]);
        let machine: FleetMachine = serde_json::from_value(value).expect("machine");
        machine.sample.expect("sample")
    };
    assert!(!strained(&sample(|_| {})));
    assert!(strained(&sample(
        |s| s["pressure"]["level"] = json!("critical")
    )));
    assert!(strained(
        &sample(|s| s["disk"]["level"] = json!("critical"))
    ));
    assert!(strained(&sample(|s| {
        s["pressure"]["reasons"] =
            json!([{"signal": "memory", "level": "critical", "message": "m"}]);
    })));
    assert!(strained(&sample(|s| {
        s["foldersNotResponding"] =
            json!([{"path": "/w", "since": "2026-12-22T00:00:00Z", "hint": "h"}]);
    })));
}
