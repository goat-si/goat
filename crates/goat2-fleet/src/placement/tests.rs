//! Cases from v1 PlacementPlacer.ts:330-412 @ 916b5ccc1b2 (its placer tests run through SSH
//! dispatch and SQLite; here the same rules on the pure steps).

use super::*;
use crate::admission::{AdmitRefusal, FencedRefusal, PlacementKey};

fn attempt(state: AttemptState) -> RecordedAttempt {
    RecordedAttempt {
        owner_key: "goal:g1".to_owned(),
        attempt: 3,
        issued_at_ms: 1_790_000_000_000,
        fence: 41,
        target: "mac-studio".to_owned(),
        payload_json: r#"{"prompt":"first"}"#.to_owned(),
        state,
        thread_id: None,
        run_id: None,
        rerun_by: None,
    }
}

fn first_send() -> Send {
    Send {
        target: "mac-studio".to_owned(),
        key: PlacementKey {
            owner_key: "goal:g1".to_owned(),
            attempt: 3,
            issued_at_ms: 1_790_000_000_000,
            fence: 41,
        },
        payload_json: r#"{"prompt":"first"}"#.to_owned(),
    }
}

#[test]
fn a_new_attempt_and_its_resend_send_the_same_key_payload_and_target() {
    let a = attempt(AttemptState::Unknown);
    assert_eq!(
        place(Resolution::Created(a.clone())),
        PlaceStep::Send(first_send())
    );
    assert_eq!(place(Resolution::Resend(a)), PlaceStep::Send(first_send()));
}

#[test]
fn unknown_on_another_target_sends_nothing_anywhere() {
    assert_eq!(
        place(Resolution::PinnedElsewhere(attempt(AttemptState::Unknown))),
        PlaceStep::Done(PlacedOutcome::Unknown {
            attempt: 3,
            target: "mac-studio".to_owned(),
            message: "An earlier attempt on mac-studio has an unknown outcome; nothing is sent elsewhere."
                .to_owned(),
        })
    );
}

#[test]
fn an_attempt_already_started_starts_nothing() {
    let a = RecordedAttempt {
        thread_id: Some("t1".to_owned()),
        run_id: Some("r1".to_owned()),
        ..attempt(AttemptState::Started)
    };
    assert_eq!(
        place(Resolution::Started(a)),
        PlaceStep::Done(PlacedOutcome::Started {
            attempt: 3,
            thread_id: "t1".to_owned(),
            run_id: Some("r1".to_owned()),
        })
    );
}

#[test]
fn a_started_answer_records_the_thread_and_run() {
    let settled = settle(
        &attempt(AttemptState::Unknown),
        TargetAnswer::Started {
            thread_id: "t1".to_owned(),
            run_id: Some("r1".to_owned()),
        },
    );
    assert_eq!(
        settled.write,
        Some(RecordWrite::Started {
            owner_key: "goal:g1".to_owned(),
            attempt: 3,
            thread_id: "t1".to_owned(),
            run_id: Some("r1".to_owned()),
        })
    );
    assert!(matches!(settled.outcome, PlacedOutcome::Started { .. }));
}

#[test]
fn only_the_fenced_row_frees_a_new_attempt_and_its_idle_thread_is_kept_for_cleanup() {
    let settled = settle(
        &attempt(AttemptState::Unknown),
        TargetAnswer::NotStarted {
            thread_id: Some("idle".to_owned()),
            reason: "launch interrupted".to_owned(),
            refused: None,
        },
    );
    assert_eq!(
        settled,
        Settled {
            write: Some(RecordWrite::NotStarted {
                owner_key: "goal:g1".to_owned(),
                attempt: 3,
                thread_id: Some("idle".to_owned()),
            }),
            outcome: PlacedOutcome::NotStarted {
                attempt: 3,
                message: "This placement did not start here: launch interrupted.".to_owned(),
                refused: None,
            },
        }
    );
}

#[test]
fn a_full_or_cordoned_target_settles_not_started_and_frees_a_new_attempt_elsewhere() {
    for refusal in [FencedRefusal::Full, FencedRefusal::Cordoned] {
        let settled = settle(
            &attempt(AttemptState::Unknown),
            TargetAnswer::NotStarted {
                thread_id: None,
                reason: refusal.classification().to_owned(),
                refused: Some(refusal),
            },
        );
        assert_eq!(
            settled,
            Settled {
                write: Some(RecordWrite::NotStarted {
                    owner_key: "goal:g1".to_owned(),
                    attempt: 3,
                    thread_id: None,
                }),
                outcome: PlacedOutcome::NotStarted {
                    attempt: 3,
                    message: refusal.message().to_owned(),
                    refused: Some(refusal),
                },
            }
        );
    }
}

#[test]
fn an_answer_never_received_or_not_fenced_leaves_the_attempt_unknown_on_its_target() {
    let answers = [
        TargetAnswer::NoAnswer("timed out".to_owned()),
        TargetAnswer::NoAnswer("mesh closed".to_owned()),
        TargetAnswer::Refused(AdmitRefusal::Expired),
        TargetAnswer::Refused(AdmitRefusal::Future),
        TargetAnswer::Refused(AdmitRefusal::PlacerBound),
        TargetAnswer::Conflicting,
        TargetAnswer::Pending,
        TargetAnswer::StoreUnavailable("disk".to_owned()),
    ];
    for answer in answers {
        let message = answer.message();
        let settled = settle(&attempt(AttemptState::Unknown), answer);
        assert_eq!(
            settled,
            Settled {
                write: None,
                outcome: PlacedOutcome::Unknown {
                    attempt: 3,
                    target: "mac-studio".to_owned(),
                    message,
                },
            }
        );
    }
}

#[test]
fn recover_resends_an_unknown_attempt_only_to_its_own_target() {
    assert_eq!(recover(None), RecoverStep::NotSent);
    assert_eq!(
        recover(Some(attempt(AttemptState::Unknown))),
        RecoverStep::Send(first_send())
    );
    let chosen = RecordedAttempt {
        rerun_by: Some("jun".to_owned()),
        ..attempt(AttemptState::Unknown)
    };
    assert_eq!(
        recover(Some(chosen)),
        RecoverStep::RerunChosen { attempt: 3 }
    );
    assert_eq!(
        recover(Some(attempt(AttemptState::NotStarted))),
        RecoverStep::Done(PlacedOutcome::NotStarted {
            attempt: 3,
            message: "not started".to_owned(),
            refused: None,
        })
    );
    let started = RecordedAttempt {
        thread_id: Some("t1".to_owned()),
        ..attempt(AttemptState::Started)
    };
    assert_eq!(
        recover(Some(started)),
        RecoverStep::Done(PlacedOutcome::Started {
            attempt: 3,
            thread_id: "t1".to_owned(),
            run_id: None,
        })
    );
}

/// Review r2 P1: placer A's send is admitted (or fenced full) on the target and its answer is lost;
/// after a failover placer B recovers the same unknown attempt from the shared record and resends
/// it. The target, storing rows by key, must find A's row: B's copy never starts a second launch.
#[test]
fn a_resend_from_another_placer_after_failover_finds_the_first_placers_row() {
    use crate::admission::{AdmitContext, AdmitDecision, Reservation, admit};
    use std::collections::BTreeMap;

    let free = AdmitContext {
        now_ms: 1_790_000_000_000,
        watermark_ms: 0,
        placer_rows: 0,
        cordoned: false,
        pending: 0,
        live: 0,
        max_threads: None,
    };
    let full = AdmitContext {
        max_threads: Some(0),
        ..free
    };
    for (first, then_free) in [(free, free), (full, free)] {
        // The target's rows, looked up by the key a send carries (the host's store).
        let mut rows: BTreeMap<PlacementKey, Reservation> = BTreeMap::new();
        let RecoverStep::Send(from_a) = recover(Some(attempt(AttemptState::Unknown))) else {
            panic!("an unknown attempt is resent");
        };
        match admit(
            rows.get(&from_a.key),
            from_a.key.clone(),
            "node-a",
            "digest-1",
            &first,
        ) {
            AdmitDecision::Admitted(row) | AdmitDecision::RefusedFenced(row) => {
                rows.insert(row.key.clone(), row);
            }
            other => panic!("unexpected {other:?}"),
        }
        // A's answer was lost; B recovers the same attempt from the record.
        let RecoverStep::Send(from_b) = recover(Some(attempt(AttemptState::Unknown))) else {
            panic!("an unknown attempt is resent");
        };
        assert_eq!(from_b, from_a);
        let again = admit(
            rows.get(&from_b.key),
            from_b.key.clone(),
            "node-b",
            "digest-1",
            &then_free,
        );
        let AdmitDecision::Known(row) = again else {
            panic!("B's resend must be answered from A's row, got {again:?}");
        };
        assert_eq!(row.placer, "node-a");
    }
}

fn candidate(host_key: Option<&str>) -> PlacementCandidate {
    PlacementCandidate {
        host_key: host_key.map(str::to_owned),
        reachable: true,
        compatible: true,
        drain_state: DrainState::Active,
        pressure_level: Some(HostPressureLevel::Ok),
        load_per_core: Some(0.25),
        running: 0,
        pending: 0,
        heavy_slots: 0,
        max_threads: Some(8),
        memory_free_ratio: Some(0.75),
        disk_available_bytes: Some(100 * (1 << 30)),
        platform_os: Some("linux".to_owned()),
        providers: vec![PlacementProvider {
            instance_id: "codex-main".to_owned(),
            driver: "codex".to_owned(),
            active: true,
        }],
        relayed: false,
    }
}

#[test]
fn score_and_rank_excludes_unhealthy_cordoned_full_and_mismatched_candidates() {
    let mut unreachable = candidate(Some("unreach"));
    unreachable.reachable = false;

    let mut incompat = candidate(Some("incompat"));
    incompat.compatible = false;

    let mut cordoned = candidate(Some("cordoned"));
    cordoned.drain_state = DrainState::Cordoned;

    let mut draining = candidate(Some("draining"));
    draining.drain_state = DrainState::Draining;

    let mut drained = candidate(Some("drained"));
    drained.drain_state = DrainState::Drained;

    let mut critical = candidate(Some("critical"));
    critical.pressure_level = Some(HostPressureLevel::Critical);

    let mut full = candidate(Some("full"));
    full.max_threads = Some(4);
    full.running = 2;
    full.pending = 2;

    let mut low_disk = candidate(Some("low-disk"));
    low_disk.disk_available_bytes = Some(1024);

    let mut unknown_disk = candidate(Some("no-disk"));
    unknown_disk.disk_available_bytes = None;

    let mut wrong_os = candidate(Some("mac-box"));
    wrong_os.platform_os = Some("darwin".to_owned());

    let mut inactive_provider = candidate(Some("inactive-prov"));
    inactive_provider.providers[0].active = false;

    let good = candidate(Some("good"));

    let reqs = PlacementRequirements {
        platform: Some("linux".to_owned()),
        provider_instance_id: Some("codex-main".to_owned()),
        driver: Some("codex".to_owned()),
        min_disk_bytes: Some(10 * (1 << 30)),
        prefer_direct: true,
    };

    let ranking = score_and_rank_candidates(
        &[
            unreachable,
            incompat,
            cordoned,
            draining,
            drained,
            critical,
            full,
            low_disk,
            unknown_disk,
            wrong_os,
            inactive_provider,
            good,
        ],
        &reqs,
    );

    assert_eq!(ranking.eligible.len(), 1);
    assert_eq!(ranking.eligible[0].rank, 1);
    assert_eq!(ranking.eligible[0].host_key.as_deref(), Some("good"));
    assert_eq!(ranking.recommended, Some(Some("good".to_owned())));

    let skipped_reasons = |host: &str| -> Vec<&'static str> {
        ranking
            .skipped
            .iter()
            .find(|s| s.host_key.as_deref() == Some(host))
            .expect("skipped entry")
            .reasons
            .iter()
            .map(PlacementExclusionReason::as_str)
            .collect()
    };
    assert_eq!(skipped_reasons("unreach"), vec!["unreachable"]);
    assert_eq!(skipped_reasons("incompat"), vec!["incompatible"]);
    assert_eq!(skipped_reasons("cordoned"), vec!["cordoned"]);
    assert_eq!(skipped_reasons("draining"), vec!["draining"]);
    assert_eq!(skipped_reasons("drained"), vec!["drained"]);
    assert_eq!(skipped_reasons("critical"), vec!["critical_pressure"]);
    assert_eq!(skipped_reasons("full"), vec!["at_capacity"]);
    assert_eq!(skipped_reasons("low-disk"), vec!["insufficient_disk"]);
    assert_eq!(skipped_reasons("no-disk"), vec!["insufficient_disk"]);
    assert_eq!(skipped_reasons("mac-box"), vec!["platform_mismatch"]);
    assert_eq!(
        skipped_reasons("inactive-prov"),
        vec!["missing_provider_instance", "missing_driver"]
    );
}

#[test]
fn score_and_rank_orders_by_pressure_direct_route_load_running_memory_disk_and_key() {
    let mut elevated = candidate(Some("z-elevated"));
    elevated.pressure_level = Some(HostPressureLevel::Elevated);
    elevated.load_per_core = Some(0.05);

    let mut relayed = candidate(Some("a-relayed"));
    relayed.relayed = true;
    relayed.load_per_core = Some(0.05);

    let mut heavy_load = candidate(Some("b-load"));
    heavy_load.load_per_core = Some(0.90);

    let mut busy_threads = candidate(Some("c-busy"));
    busy_threads.load_per_core = Some(0.30);
    busy_threads.running = 3;

    let mut low_mem = candidate(Some("d-mem"));
    low_mem.load_per_core = Some(0.30);
    low_mem.running = 1;
    low_mem.memory_free_ratio = Some(0.20);

    let mut high_mem_low_disk = candidate(Some("e-disk"));
    high_mem_low_disk.load_per_core = Some(0.30);
    high_mem_low_disk.running = 1;
    high_mem_low_disk.memory_free_ratio = Some(0.80);
    high_mem_low_disk.disk_available_bytes = Some(20 * (1 << 30));

    let mut tie_b = candidate(Some("f-tie-b"));
    tie_b.load_per_core = Some(0.30);
    tie_b.running = 1;
    tie_b.memory_free_ratio = Some(0.80);
    tie_b.disk_available_bytes = Some(80 * (1 << 30));

    let mut tie_a = candidate(Some("f-tie-a"));
    tie_a.load_per_core = Some(0.30);
    tie_a.running = 1;
    tie_a.memory_free_ratio = Some(0.80);
    tie_a.disk_available_bytes = Some(80 * (1 << 30));

    let mut local_tie = candidate(None);
    local_tie.load_per_core = Some(0.30);
    local_tie.running = 1;
    local_tie.memory_free_ratio = Some(0.80);
    local_tie.disk_available_bytes = Some(80 * (1 << 30));

    let reqs = PlacementRequirements {
        prefer_direct: true,
        ..Default::default()
    };
    let ranking = score_and_rank_candidates(
        &[
            elevated,
            relayed.clone(),
            heavy_load,
            busy_threads,
            low_mem,
            high_mem_low_disk,
            tie_b,
            tie_a,
            local_tie.clone(),
        ],
        &reqs,
    );

    let keys: Vec<Option<&str>> = ranking
        .eligible
        .iter()
        .map(|r| r.host_key.as_deref())
        .collect();
    assert_eq!(
        keys,
        vec![
            None,
            Some("f-tie-a"),
            Some("f-tie-b"),
            Some("e-disk"),
            Some("d-mem"),
            Some("c-busy"),
            Some("b-load"),
            Some("a-relayed"),
            Some("z-elevated"),
        ]
    );
    assert_eq!(ranking.recommended, Some(None));
    assert_eq!(ranking.eligible[0].rank, 1);
    assert!(ranking.eligible[7].relayed);

    // When prefer_direct is false, the lower-load relayed host outranks the higher-load local host.
    let no_direct_pref = PlacementRequirements {
        prefer_direct: false,
        ..Default::default()
    };
    let ranking2 = score_and_rank_candidates(&[local_tie, relayed], &no_direct_pref);
    assert_eq!(ranking2.recommended, Some(Some("a-relayed".to_owned())));
}

#[test]
fn platform_normalization_matches_macos_and_windows_aliases() {
    let mut mac = candidate(Some("mac"));
    mac.platform_os = Some("macos".to_owned());
    let mut win = candidate(Some("win"));
    win.platform_os = Some("windows".to_owned());

    let req_mac = PlacementRequirements {
        platform: Some("darwin".to_owned()),
        ..Default::default()
    };
    let r_mac = score_and_rank_candidates(&[mac.clone(), win.clone()], &req_mac);
    assert_eq!(r_mac.recommended, Some(Some("mac".to_owned())));

    let req_win = PlacementRequirements {
        platform: Some("WIN32".to_owned()),
        ..Default::default()
    };
    let r_win = score_and_rank_candidates(&[mac, win], &req_win);
    assert_eq!(r_win.recommended, Some(Some("win".to_owned())));
}

#[test]
fn heavy_slots_lower_the_score_and_break_ties_but_leave_the_cap_to_running_work() {
    // Same load and running count; one machine also holds parked runs and preparations.
    // Load 0.5 keeps both scores below the 100 ceiling so the full penalty shows.
    let mut calm = candidate(Some("a-calm"));
    calm.load_per_core = Some(0.5);
    let mut heavy = calm.clone();
    heavy.host_key = Some("b-heavy".to_owned());
    heavy.heavy_slots = 4;
    let reqs = PlacementRequirements::default();
    let ranking = score_and_rank_candidates(&[heavy.clone(), calm.clone()], &reqs);
    let keys: Vec<_> = ranking
        .eligible
        .iter()
        .map(|r| r.host_key.as_deref())
        .collect();
    assert_eq!(keys, vec![Some("a-calm"), Some("b-heavy")]);
    let score = |key: &str| {
        ranking
            .eligible
            .iter()
            .find(|r| r.host_key.as_deref() == Some(key))
            .map(|r| (r.score, r.heavy_slots))
            .unwrap()
    };
    let (calm_score, calm_slots) = score("a-calm");
    let (heavy_score, heavy_slots) = score("b-heavy");
    assert_eq!((calm_slots, heavy_slots), (0, 4));
    assert!(heavy_score < calm_score, "{heavy_score} < {calm_score}");
    assert_eq!(calm_score - heavy_score, 6.0, "1.5 per held heavy slot");

    // The heavy machine wins the tie-break against a key that sorts later only on its own merit.
    let mut later = calm.clone();
    later.host_key = Some("0-first-key".to_owned());
    later.heavy_slots = 1;
    let r = score_and_rank_candidates(&[later, calm.clone()], &reqs);
    assert_eq!(r.recommended, Some(Some("a-calm".to_owned())));

    // The fixed cap follows the target's scheduler, which frees a parked run's slot: a machine
    // whose cap of 4 holds four parked runs (0 running) still admits, so it stays eligible,
    // ranked behind the calm one; running + pending reaching the cap still refuses it.
    let mut parked = candidate(Some("c-parked"));
    parked.load_per_core = Some(0.5);
    parked.heavy_slots = 4;
    parked.max_threads = Some(4);
    let r = score_and_rank_candidates(&[parked.clone(), calm.clone()], &reqs);
    let keys: Vec<_> = r.eligible.iter().map(|r| r.host_key.as_deref()).collect();
    assert_eq!(keys, vec![Some("a-calm"), Some("c-parked")]);
    let mut full = parked;
    full.running = 2;
    full.pending = 2;
    let r = score_and_rank_candidates(&[full, calm], &reqs);
    assert_eq!(r.skipped.len(), 1);
    assert_eq!(
        r.skipped[0].reasons,
        vec![PlacementExclusionReason::AtCapacity]
    );

    // Heavy slots below running never lower the busy count.
    let mut stale = candidate(Some("d-stale"));
    stale.running = 3;
    stale.heavy_slots = 1;
    let mut fresh = candidate(Some("e-fresh"));
    fresh.running = 3;
    fresh.heavy_slots = 3;
    let r = score_and_rank_candidates(&[stale, fresh], &reqs);
    assert_eq!(r.eligible[0].score, r.eligible[1].score);
}

#[test]
fn a_lost_machine_is_skipped_and_the_next_healthy_one_is_chosen() {
    let mut best = candidate(Some("a-best"));
    best.load_per_core = Some(0.05);
    let mut next = candidate(Some("b-next"));
    next.load_per_core = Some(0.40);
    let mut draining = candidate(Some("c-draining"));
    draining.load_per_core = Some(0.01);
    draining.drain_state = DrainState::Draining;
    let reqs = PlacementRequirements::default();

    let before = score_and_rank_candidates(&[best.clone(), next.clone(), draining.clone()], &reqs);
    assert_eq!(before.recommended, Some(Some("a-best".to_owned())));

    // The best machine goes away (its last status is still cached, so its numbers still look best).
    best.reachable = false;
    let after = score_and_rank_candidates(&[best.clone(), next.clone(), draining.clone()], &reqs);
    assert_eq!(after.recommended, Some(Some("b-next".to_owned())));
    assert_eq!(after.eligible.len(), 1);
    assert_eq!(after.no_eligible_host(), None);
    let reasons = |host: &str| {
        after
            .skipped
            .iter()
            .find(|s| s.host_key.as_deref() == Some(host))
            .map(|s| s.reasons.clone())
            .unwrap()
    };
    assert_eq!(
        reasons("a-best"),
        vec![PlacementExclusionReason::Unreachable]
    );
    assert_eq!(
        reasons("c-draining"),
        vec![PlacementExclusionReason::Draining]
    );
    // Deterministic: input order does not change the pick.
    let shuffled =
        score_and_rank_candidates(&[draining.clone(), next.clone(), best.clone()], &reqs);
    assert_eq!(shuffled.recommended, after.recommended);

    // The next one goes away too: no recommendation, and a structured reason instead of a guess.
    next.reachable = false;
    next.compatible = false;
    let none = score_and_rank_candidates(&[best, next, draining], &reqs);
    assert_eq!(none.recommended, None);
    let refusal = none.no_eligible_host().expect("structured refusal");
    assert_eq!(NoEligibleHost::CODE, "no_eligible_host");
    assert_eq!(refusal.candidates, 3);
    assert_eq!(
        refusal.reasons,
        vec![
            (PlacementExclusionReason::Unreachable, 2),
            (PlacementExclusionReason::Incompatible, 1),
            (PlacementExclusionReason::Draining, 1),
        ]
    );

    // No candidates at all is also a structured refusal.
    let empty = score_and_rank_candidates(&[], &reqs);
    assert_eq!(
        empty.no_eligible_host(),
        Some(NoEligibleHost {
            candidates: 0,
            reasons: vec![]
        })
    );
}

/// P4-17: a host whose scheduler is holding new runs (restart recovery, a bounded update hold, a
/// pressure hold) reports running 0, waiting N and can still read pressure ok with a low load. It
/// is saturated: heavy work sent there only queues, so any host without a queue ranks first.
#[test]
fn a_host_holding_queued_runs_ranks_after_every_host_without_a_queue() {
    let reqs = PlacementRequirements::default();
    let mut held = candidate(Some("a-held"));
    held.load_per_core = Some(0.05);
    held.max_threads = None;
    held.pending = 3;
    let mut working = candidate(Some("b-working"));
    working.load_per_core = Some(0.40);
    working.max_threads = None;
    working.running = 1;
    working.heavy_slots = 2;

    let r = score_and_rank_candidates(&[held.clone(), working.clone()], &reqs);
    assert_eq!(r.recommended, Some(Some("b-working".to_owned())));
    assert!(r.skipped.is_empty(), "a queue never excludes a host");
    let out = Value::Object(r.to_json());
    assert_eq!(out["eligible"][0]["host"], "b-working");
    assert_eq!(out["eligible"][0]["waiting"], 0);
    assert_eq!(out["eligible"][1]["host"], "a-held");
    assert_eq!(out["eligible"][1]["waiting"], 3);
    // Queued runs are busy work too: 1.5 each, on top of what the host holds. Load 0.5 keeps the
    // score below the 100 ceiling so the full penalty shows.
    let at_half = |pending: u32| {
        let mut c = held.clone();
        c.load_per_core = Some(0.5);
        c.heavy_slots = 2;
        c.pending = pending;
        score_and_rank_candidates(&[c], &reqs).eligible[0].score
    };
    assert_eq!(at_half(0) - at_half(3), 4.5);

    // Every host saturated: the one with the least work, queue included, is still recommended.
    let mut less = held.clone();
    less.host_key = Some("c-less".to_owned());
    less.pending = 1;
    less.load_per_core = Some(0.30);
    let r = score_and_rank_candidates(&[held, less], &reqs);
    assert_eq!(r.recommended, Some(Some("c-less".to_owned())));
    assert_eq!(r.no_eligible_host(), None);

    // Elevated pressure does not hold admission, so a host there with no queue starts the work at
    // once and ranks before an ok host whose scheduler holds new runs.
    let mut held_ok = candidate(Some("d-held-ok"));
    held_ok.max_threads = None;
    held_ok.pending = 5;
    let mut elevated = candidate(Some("e-elevated"));
    elevated.max_threads = None;
    elevated.pressure_level = Some(HostPressureLevel::Elevated);
    let r = score_and_rank_candidates(&[held_ok, elevated], &reqs);
    assert_eq!(r.recommended, Some(Some("e-elevated".to_owned())));
}
