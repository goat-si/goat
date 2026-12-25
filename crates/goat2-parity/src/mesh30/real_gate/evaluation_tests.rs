use super::*;
use serde_json::{Value, json};

fn inputs() -> (Value, Value, Observation) {
    let mut machines = Vec::new();
    let mut events = Vec::new();
    let mut obs = Observation {
        frames_seen: 10_000,
        churn_changes: 1,
        churn_start_ms: Some(1),
        churn_end_ms: Some(2),
        ..Observation::default()
    };
    for n in 1..=30 {
        let id = format!("mesh30-machine-{n:02}");
        machines.push(json!({"nodeId": id, "synced": true, "dials": 1, "history": [{"startedMs": 1, "connectedMs": 2, "failedMs": null}]}));
        events.push(json!({"nodeId": id, "kind": "subscribe", "after": null}));
        for j in 0..if n <= 10 { 334 } else { 333 } {
            obs.cards
                .insert(format!("mesh30-m{n:02}-t{j:04}"), Some(id.clone()));
        }
    }
    // Do not overlap the handmade dial intervals.
    for (i, m) in machines.iter_mut().enumerate() {
        m["history"][0]["startedMs"] = json!(i * 2 + 1);
        m["history"][0]["connectedMs"] = json!(i * 2 + 2);
    }
    (
        json!({"machines": machines, "maxDialsInFlight": 4}),
        json!({"events": events}),
        obs,
    )
}

#[test]
fn a2_refuses_snapshots_without_gate_order() {
    let (host, remotes, obs) = inputs();
    let result = evaluate_drop(Some(&host), Some(&host), Some(&remotes), &obs, 200);
    for name in ["boot dial limit", "dial limit"] {
        let gate = result.gates.iter().find(|g| g.name == name).unwrap();
        assert!(
            !gate.pass && gate.detail.contains("no gate order"),
            "{gate:?}"
        );
    }
}

/// Review of ead4e95: the fake remotes log fractional-ms times (`now_ms` is an f64); the gate
/// read them as integers and reported 0/30 on real logs that matched. These events go through
/// serde_json text, as the runner reads them.
#[test]
fn fractional_event_times_from_a_real_log_are_read() {
    let (host, mut remotes, mut obs) = inputs();
    obs.drop_start_ms = Some(100);
    obs.drop_end_ms = Some(200);
    let events = remotes["events"].as_array_mut().unwrap();
    for n in 1..=30 {
        let id = format!("mesh30-machine-{n:02}");
        let cursor = json!({"epoch":"remote", "cardSeq":n});
        events.extend([
            json!({"nodeId":id,"kind":"open","connectionId":1,"at":90.25}),
            json!({"nodeId":id,"kind":"caught_up","connectionId":1,"cursor":cursor,"at":99.5}),
            json!({"nodeId":id,"kind":"drop","connectionId":1,"at":100.75}),
            json!({"nodeId":id,"kind":"open","connectionId":2,"at":105.125}),
            json!({"nodeId":id,"kind":"subscribe","connectionId":2,"after":cursor,"at":110.9}),
        ]);
    }
    let remotes: Value = serde_json::from_str(&remotes.to_string()).unwrap();
    let result = evaluate_drop(Some(&host), Some(&host), Some(&remotes), &obs, 200);
    for name in ["remotes reconnected", "resume from the delivered cursor"] {
        let g = result.gates.iter().find(|g| g.name == name).unwrap();
        assert!(g.pass, "{name}: {}", g.detail);
    }
}

#[test]
fn resume_rejects_cursor_from_a_different_connection() {
    let (host, mut remotes, mut obs) = inputs();
    obs.drop_start_ms = Some(100);
    obs.drop_end_ms = Some(200);
    let events = remotes["events"].as_array_mut().unwrap();
    for n in 1..=30 {
        let id = format!("mesh30-machine-{n:02}");
        let cursor = json!({"epoch":"remote", "cardSeq":n});
        events.extend([
            json!({"nodeId":id,"kind":"open","connectionId":1,"at":90}),
            json!({"nodeId":id,"kind":"caught_up","connectionId":if n == 1 { 7 } else { 1 },"cursor":cursor,"at":99}),
            json!({"nodeId":id,"kind":"drop","connectionId":1,"at":100}),
            json!({"nodeId":id,"kind":"open","connectionId":2,"at":105}),
            json!({"nodeId":id,"kind":"subscribe","connectionId":2,"after":cursor,"at":110}),
        ]);
    }
    let result = evaluate_drop(Some(&host), Some(&host), Some(&remotes), &obs, 200);
    let gate = result
        .gates
        .iter()
        .find(|g| g.name == "resume from the delivered cursor")
        .unwrap();
    assert!(!gate.pass, "{gate:?}");
    let events = remotes["events"].as_array_mut().unwrap();
    let caught = events
        .iter_mut()
        .find(|e| e["kind"] == "caught_up" && e["nodeId"] == "mesh30-machine-01")
        .unwrap();
    caught["connectionId"] = json!(1);
    let good = evaluate_drop(Some(&host), Some(&host), Some(&remotes), &obs, 200);
    assert!(
        good.gates
            .iter()
            .find(|g| g.name == "resume from the delivered cursor")
            .unwrap()
            .pass
    );
    let events = remotes["events"].as_array_mut().unwrap();
    let index = events
        .iter()
        .position(|e| {
            e["kind"] == "subscribe" && e["nodeId"] == "mesh30-machine-01" && e["at"] == 110
        })
        .unwrap();
    events[index]["connectionId"] = json!(3);
    events.insert(
        index,
        json!({"nodeId":"mesh30-machine-01", "kind":"open", "connectionId":3, "at":108}),
    );
    let result = evaluate_drop(Some(&host), Some(&host), Some(&remotes), &obs, 200);
    assert!(
        !result
            .gates
            .iter()
            .find(|g| g.name == "resume from the delivered cursor")
            .unwrap()
            .pass
    );
}

/// Review of 183bd7e: the runner's cutoff is taken before it sends POST /drop, so a change a
/// remote generated between that and its own link closing isn't churn after the drop. Each
/// machine's cutoff is its own drop event in the remotes' log.
#[test]
fn churn_after_the_drop_uses_each_machines_own_drop_time() {
    let (host, mut remotes, mut obs) = inputs();
    obs.drop_start_ms = Some(100);
    obs.drop_end_ms = Some(500);
    obs.drop_frames = 1;
    let events = remotes["events"].as_array_mut().unwrap();
    for n in 1..=30 {
        let id = format!("mesh30-machine-{n:02}");
        let cursor = json!({"epoch": "remote", "cardSeq": n});
        // Machine 01's link closes at 120.4 ms, 20 ms after the runner's cutoff.
        let drop_at = if n == 1 { 120.4 } else { 100.2 };
        events.extend([
            json!({"nodeId": id, "kind": "open", "connectionId": 0, "at": 90.0}),
            json!({"nodeId": id, "kind": "caught_up", "connectionId": 0, "cursor": cursor, "at": 99.0}),
            json!({"nodeId": id, "kind": "drop", "connectionId": 0, "at": drop_at}),
            json!({"nodeId": id, "kind": "open", "connectionId": 1, "at": 130.0}),
            json!({"nodeId": id, "kind": "subscribe", "connectionId": 1, "after": cursor, "at": 131.0}),
        ]);
    }
    let stamp = |ms: f64| super::super::metrics::rfc3339_ms(ms);
    let churn = |obs: &Observation| {
        evaluate_drop(Some(&host), Some(&host), Some(&remotes), obs, 500)
            .gates
            .into_iter()
            .find(|g| g.name == "churn after the drop")
            .unwrap()
    };
    // Generated at 110 ms: after the runner's cutoff, before machine 01's own drop.
    obs.drop_changes = 1;
    obs.drop_change_stamps = vec![("mesh30-machine-01".into(), stamp(110.0))];
    assert!(!churn(&obs).pass, "a change from before its link closed");
    // Same millisecond as the drop doesn't count either.
    obs.drop_change_stamps = vec![("mesh30-machine-01".into(), stamp(120.0))];
    assert!(!churn(&obs).pass);
    // After its own drop: counted.
    obs.drop_change_stamps = vec![("mesh30-machine-01".into(), stamp(140.0))];
    assert!(churn(&obs).pass);
    // A machine without a drop event in the log never counts.
    obs.drop_change_stamps = vec![("mesh30-machine-99".into(), stamp(140.0))];
    assert!(!churn(&obs).pass);
}

#[test]
fn drop_gates_refuse_missing_or_wrong_evidence() {
    let (mut host, mut remotes, mut obs) = inputs();
    for (i, machine) in host["machines"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .enumerate()
    {
        let seq = (i as u64) * 3;
        machine["history"][0]["startedSeq"] = json!(seq);
        machine["history"][0]["endedSeq"] = json!(seq + 1);
        machine["history"][0]["releasedSeq"] = json!(seq + 2);
    }
    obs.drop_start_ms = Some(100);
    obs.drop_end_ms = Some(200);
    obs.drop_changes = 1;
    obs.drop_frames = 1;
    obs.drop_change_stamps = vec![(
        "mesh30-machine-01".into(),
        super::super::metrics::rfc3339_ms(150.0),
    )];
    let events = remotes["events"].as_array_mut().unwrap();
    for n in 1..=30 {
        let id = format!("mesh30-machine-{n:02}");
        let cursor = json!({"epoch": "remote", "cardSeq": n});
        events.push(json!({"nodeId": id, "kind": "open", "connectionId": 0, "at": 90}));
        events.push(json!({"nodeId": id, "kind": "caught_up", "connectionId": 0, "cursor": cursor, "at": 99}));
        events.push(json!({"nodeId": id, "kind": "drop", "connectionId": 0, "at": 100}));
        events.push(json!({"nodeId": id, "kind": "open", "connectionId": 1, "at": 105}));
        events.push(json!({"nodeId": id, "kind": "subscribe", "connectionId": 1, "after": cursor, "at": 110}));
    }
    let gate = |boot: Option<&Value>,
                final_host: Option<&Value>,
                r: Option<&Value>,
                o: &Observation,
                name: &str| {
        evaluate_drop(boot, final_host, r, o, 200)
            .gates
            .into_iter()
            .find(|g| g.name == name)
            .unwrap()
            .pass
    };
    let good = evaluate_drop(Some(&host), Some(&host), Some(&remotes), &obs, 200);
    assert!(good.pass, "{:?}", good.gates);
    assert!(!gate(
        None,
        Some(&host),
        Some(&remotes),
        &obs,
        "boot dial limit"
    ));
    let mut bad_host = host.clone();
    bad_host["machines"][0]["dials"] = json!(40);
    assert!(!gate(
        Some(&bad_host),
        Some(&host),
        Some(&remotes),
        &obs,
        "boot dial limit"
    ));
    assert!(!gate(
        Some(&host),
        Some(&bad_host),
        Some(&remotes),
        &obs,
        "dial limit"
    ));
    assert!(!gate(
        Some(&host),
        Some(&host),
        None,
        &obs,
        "remotes reconnected"
    ));
    let mut bad = remotes.clone();
    let events = bad["events"].as_array_mut().unwrap();
    let sub = events
        .iter_mut()
        .find(|e| e["kind"] == "subscribe" && e["at"] == 110)
        .unwrap();
    sub["at"] = json!(201);
    assert!(!gate(
        Some(&host),
        Some(&host),
        Some(&bad),
        &obs,
        "remotes reconnected"
    ));
    let sub = bad["events"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|e| e["kind"] == "subscribe" && e["at"] == 201)
        .unwrap();
    sub["at"] = json!(110);
    sub["after"]["cardSeq"] = json!(999);
    assert!(!gate(
        Some(&host),
        Some(&host),
        Some(&bad),
        &obs,
        "resume from the delivered cursor"
    ));
    obs.drop_resets = 1;
    assert!(!gate(
        Some(&host),
        Some(&host),
        Some(&remotes),
        &obs,
        "no cards_reset across the drop"
    ));
    obs.drop_resets = 0;
    obs.drop_changes = 0;
    obs.drop_change_stamps.clear();
    assert!(!gate(
        Some(&host),
        Some(&host),
        Some(&remotes),
        &obs,
        "churn after the drop"
    ));
    obs.drop_end_ms = None;
    assert!(!gate(
        Some(&host),
        Some(&host),
        Some(&remotes),
        &obs,
        "no cards_reset across the drop"
    ));
}

/// goat2 7751d5cb066 adds startedSeq/endedSeq/releasedSeq to every dial: the gate counts from
/// them exactly. Before, a history carrying them was refused, so every real run failed.
#[test]
fn a_history_with_the_gate_order_is_counted_exactly() {
    let (mut host, remotes, obs) = inputs();
    // All 30 dials at the same millisecond (inconclusive by time), but the order shows
    // at most 4 slots held: each dial is released before the 5th after it starts.
    for (i, m) in host["machines"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .enumerate()
    {
        let s = (i as u64) * 3;
        m["history"][0] = json!({"startedMs": 1, "connectedMs": 1, "failedMs": null,
            "startedSeq": s, "endedSeq": s + 1, "releasedSeq": s + 2});
    }
    let result = evaluate(Some(&host), Some(&remotes), &obs, 100);
    assert!(result.pass, "{:?}", result.gates);
    assert_eq!(result.numbers["dialSlotsExact"], 1);
    // Five slots held at once by the order fails, whatever the times say.
    for (i, m) in host["machines"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .enumerate()
    {
        m["history"][0]["startedSeq"] = json!(i as u64);
        m["history"][0]["endedSeq"] = json!(100 + i as u64);
        m["history"][0]["releasedSeq"] = json!(200 + i as u64);
    }
    let gate = |r: &super::super::gate::Evaluation| {
        r.gates
            .iter()
            .find(|g| g.name == "dial limit")
            .unwrap()
            .pass
    };
    assert!(!gate(&evaluate(Some(&host), Some(&remotes), &obs, 100)));
    // One dial without the order beside the others: refused, never counted.
    host["machines"][0]["history"][0]
        .as_object_mut()
        .unwrap()
        .retain(|k, _| !k.ends_with("Seq"));
    assert!(!gate(&evaluate(Some(&host), Some(&remotes), &obs, 100)));
    // Every dial with endedSeq/releasedSeq but no startedSeq: refused, not the millisecond
    // fallback (review of 1f76dd6).
    // Non-overlapping times, so the millisecond fallback alone would pass these.
    for (i, m) in host["machines"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .enumerate()
    {
        let h = m["history"][0].as_object_mut().unwrap();
        h.insert("startedMs".into(), json!(i * 2 + 1));
        h.insert("connectedMs".into(), json!(i * 2 + 2));
        h.remove("startedSeq");
        h.insert("endedSeq".into(), json!(5));
        h.insert("releasedSeq".into(), json!(6));
    }
    assert!(!gate(&evaluate(Some(&host), Some(&remotes), &obs, 100)));
}

/// R-D: history keeps the last 32 dials, `dials` counts them all. A machine whose history
/// is shorter than its count can't be recounted, so the gate fails instead of trusting it.
/// Review of 83b987c: the exact path still needs valid timestamps. A dial connected before it
/// started, with an otherwise valid gate order, fails instead of being counted.
#[test]
fn the_exact_count_refuses_invalid_timestamps() {
    let (mut host, remotes, obs) = inputs();
    for (i, m) in host["machines"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .enumerate()
    {
        let s = (i as u64) * 3;
        m["history"][0] = json!({"startedMs": i * 2 + 1, "connectedMs": i * 2 + 2, "failedMs": null,
            "startedSeq": s, "endedSeq": s + 1, "releasedSeq": s + 2});
    }
    let gate = |h: &Value| {
        evaluate(Some(h), Some(&remotes), &obs, 100)
            .gates
            .into_iter()
            .find(|g| g.name == "dial limit")
            .unwrap()
    };
    assert!(gate(&host).pass);
    host["machines"][7]["history"][0]["connectedMs"] = json!(0);
    let g = gate(&host);
    assert!(!g.pass && g.detail.contains("timestamps"), "{}", g.detail);
}

#[test]
fn a_truncated_dial_history_is_not_recounted() {
    let (mut host, remotes, obs) = inputs();
    let gate = |h: &Value| {
        evaluate(Some(h), Some(&remotes), &obs, 100)
            .gates
            .into_iter()
            .find(|g| g.name == "dial limit")
            .unwrap()
    };
    assert!(gate(&host).pass);
    host["machines"][3]["dials"] = json!(40);
    let g = gate(&host);
    assert!(!g.pass && g.detail.contains("incomplete"), "{}", g.detail);
    host["machines"][3].as_object_mut().unwrap().remove("dials");
    assert!(
        !gate(&host).pass,
        "a missing dial count is not a complete history"
    );
}

#[test]
fn remote_cards_are_gated_and_local_cards_are_reported() {
    let (host, remotes, mut obs) = inputs();
    obs.cards.insert("local-goat-bot".into(), None);
    let evaluate_cards = |obs: &Observation| evaluate(Some(&host), Some(&remotes), obs, 100);
    let result = evaluate_cards(&obs);
    assert!(result.pass);
    assert_eq!(result.numbers["localCards"], 1);
    let key = "mesh30-m01-t0000";
    obs.cards.remove(key);
    assert!(!evaluate_cards(&obs).pass);
    obs.cards.insert(key.into(), None);
    assert!(!evaluate_cards(&obs).pass);
    obs.cards.insert(key.into(), Some("unknown-machine".into()));
    assert!(!evaluate_cards(&obs).pass);
}

#[test]
fn each_gate_rejects_its_own_missing_or_bad_evidence() {
    let (host, remotes, obs) = inputs();
    assert!(evaluate(Some(&host), Some(&remotes), &obs, 100).pass);
    let fails = |h: Option<&Value>, r: Option<&Value>, o: &Observation, name: &str| {
        assert!(
            !evaluate(h, r, o, 100)
                .gates
                .iter()
                .find(|g| g.name == name)
                .unwrap()
                .pass,
            "{name}"
        );
    };
    fails(None, Some(&remotes), &obs, "machines synced");
    fails(
        Some(&host),
        Some(&remotes),
        &Observation::default(),
        "observer cards",
    );
    fails(
        Some(&host),
        Some(&remotes),
        &Observation::default(),
        "live churn",
    );
    fails(
        Some(&host),
        Some(&remotes),
        &Observation::default(),
        "no resets",
    );
    fails(None, Some(&remotes), &obs, "dial limit");
    fails(Some(&host), None, &obs, "first subscribe has no cursor");
    let mut bad = host.clone();
    bad["maxDialsInFlight"] = json!(5);
    fails(Some(&bad), Some(&remotes), &obs, "dial limit");
    let mut bad = remotes.clone();
    bad["events"][0]["after"] = json!({"epoch": "old", "cardSeq": 1});
    fails(
        Some(&host),
        Some(&bad),
        &obs,
        "first subscribe has no cursor",
    );
    let mut obs = obs;
    obs.resets = 1;
    fails(Some(&host), Some(&remotes), &obs, "no resets");
}
