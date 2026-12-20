use super::*;

fn snapshot(
    host_id: &str,
    pressure: HostPressureLevel,
    running: u32,
    max_slots: u32,
    load_per_core: Option<f64>,
    free_gb: Option<f64>,
) -> OffloadHostSnapshot {
    OffloadHostSnapshot {
        host_id: host_id.to_owned(),
        pressure,
        running,
        max_slots,
        load_per_core,
        free_gb,
    }
}

fn candidate(
    host_id: &str,
    pressure: HostPressureLevel,
    running: u32,
    max_slots: u32,
    load_per_core: Option<f64>,
    free_gb: Option<f64>,
) -> OffloadCandidate {
    OffloadCandidate {
        host: snapshot(
            host_id,
            pressure,
            running,
            max_slots,
            load_per_core,
            free_gb,
        ),
        reachable: true,
        compatible: true,
        drain_state: DrainState::Active,
        relayed: false,
        relay_protected: false,
    }
}

#[test]
fn offloads_when_source_is_elevated_or_critical_and_peer_clears_margin() {
    let source = snapshot(
        "local-a",
        HostPressureLevel::Elevated,
        6,
        8,
        Some(1.8),
        Some(80.0),
    );
    let peer_ok = candidate(
        "peer-ok",
        HostPressureLevel::Ok,
        1,
        8,
        Some(0.2),
        Some(140.0),
    );
    let peer_elev = candidate(
        "peer-elev",
        HostPressureLevel::Elevated,
        1,
        8,
        Some(0.3),
        Some(140.0),
    );
    let policy = OffloadPolicy::default();

    let decision = plan_overload_offload(&source, &[peer_elev, peer_ok], &policy);
    let OffloadDecision::Offload(rec) = decision else {
        panic!("expected Offload decision, got {decision:?}");
    };
    assert_eq!(rec.target_host_id, "peer-ok");
    assert!(rec.health_margin >= policy.min_health_margin);
    assert_eq!(rec.eligible_peer_count, 2);
    assert!(rec.skipped.is_empty());
    assert!(!rec.reason.is_empty());
}

#[test]
fn enforces_anti_ping_pong_hysteresis_margin_and_exact_boundary() {
    let source = snapshot(
        "local-a",
        HostPressureLevel::Elevated,
        4,
        8,
        Some(1.4),
        Some(100.0),
    );
    let slightly_better = candidate(
        "peer-close",
        HostPressureLevel::Elevated,
        3,
        8,
        Some(1.2),
        Some(110.0),
    );
    let policy = OffloadPolicy {
        min_health_margin: 15.0,
        ..OffloadPolicy::default()
    };

    let decision = plan_overload_offload(&source, std::slice::from_ref(&slightly_better), &policy);
    let OffloadDecision::StayLocal(StayReason::InsufficientHealthMargin {
        best_candidate_id,
        observed_margin,
        required_margin,
        ..
    }) = decision
    else {
        panic!("expected InsufficientHealthMargin, got {decision:?}");
    };
    assert_eq!(best_candidate_id, "peer-close");
    assert!(observed_margin < required_margin);

    // Exact boundary margin must succeed without IEEE-754 drift.
    let exact_policy = OffloadPolicy {
        min_health_margin: observed_margin,
        ..OffloadPolicy::default()
    };
    let exact_decision = plan_overload_offload(&source, &[slightly_better], &exact_policy);
    assert_eq!(exact_decision.target_host_id(), Some("peer-close"));
}

#[test]
fn filters_unhealthy_at_capacity_draining_low_disk_excluded_and_relay_protected_peers() {
    let source = snapshot(
        "local-a",
        HostPressureLevel::Critical,
        8,
        8,
        Some(3.5),
        Some(12.0),
    );
    let mut policy = OffloadPolicy {
        min_free_gb: 20.0,
        ..OffloadPolicy::default()
    };
    policy.excluded_hosts.insert("peer-excluded".to_owned());

    let mut unreachable = candidate(
        "peer-unreachable",
        HostPressureLevel::Ok,
        0,
        8,
        Some(0.1),
        Some(100.0),
    );
    unreachable.reachable = false;

    let mut incompatible = candidate(
        "peer-incompat",
        HostPressureLevel::Ok,
        0,
        8,
        Some(0.1),
        Some(100.0),
    );
    incompatible.compatible = false;

    let mut draining = candidate(
        "peer-draining",
        HostPressureLevel::Ok,
        0,
        8,
        Some(0.1),
        Some(100.0),
    );
    draining.drain_state = DrainState::Draining;

    let critical = candidate(
        "peer-critical",
        HostPressureLevel::Critical,
        0,
        8,
        Some(0.1),
        Some(100.0),
    );
    let low_disk = candidate(
        "peer-lowdisk",
        HostPressureLevel::Ok,
        0,
        8,
        Some(0.1),
        Some(19.9),
    );
    let at_cap = candidate(
        "peer-full",
        HostPressureLevel::Ok,
        8,
        8,
        Some(0.1),
        Some(100.0),
    );
    let zero_cap = candidate(
        "peer-zero",
        HostPressureLevel::Ok,
        0,
        0,
        Some(0.1),
        Some(100.0),
    );
    let excluded = candidate(
        "peer-excluded",
        HostPressureLevel::Ok,
        0,
        8,
        Some(0.1),
        Some(100.0),
    );

    let mut relay_prot = candidate(
        "peer-relay-prot",
        HostPressureLevel::Ok,
        0,
        8,
        Some(0.1),
        Some(100.0),
    );
    relay_prot.relay_protected = true;

    let self_dup = candidate(
        "local-a",
        HostPressureLevel::Ok,
        0,
        8,
        Some(0.1),
        Some(100.0),
    );
    let nan_load = candidate(
        "peer-nan",
        HostPressureLevel::Ok,
        0,
        8,
        Some(f64::NAN),
        Some(100.0),
    );
    let padded_id = candidate(
        "peer-excluded ",
        HostPressureLevel::Ok,
        0,
        8,
        Some(0.1),
        Some(100.0),
    );
    let unknown_pressure = candidate(
        "peer-unknown",
        HostPressureLevel::Unknown("weird".to_owned()),
        0,
        8,
        Some(0.1),
        Some(100.0),
    );

    let decision = plan_overload_offload(
        &source,
        &[
            unreachable,
            incompatible,
            draining,
            critical,
            low_disk,
            at_cap,
            zero_cap,
            excluded,
            relay_prot,
            self_dup,
            nan_load,
            padded_id,
            unknown_pressure,
        ],
        &policy,
    );
    let OffloadDecision::StayLocal(StayReason::AllPeersUnhealthy { skipped, .. }) = decision else {
        panic!("expected AllPeersUnhealthy, got {decision:?}");
    };
    assert_eq!(skipped.len(), 13);
    assert!(
        skipped.iter().any(|s| s.host_id == "peer-draining"
            && s.reasons.contains(&CandidateExclusionReason::Draining))
    );
    assert!(skipped.iter().any(|s| {
        s.host_id == "peer-lowdisk"
            && s.reasons
                .contains(&CandidateExclusionReason::InsufficientDisk)
    }));
    assert!(
        skipped.iter().any(|s| s.host_id == "peer-full"
            && s.reasons.contains(&CandidateExclusionReason::AtCapacity))
    );
    assert!(skipped.iter().any(|s| {
        s.host_id == "peer-excluded"
            && s.reasons
                .contains(&CandidateExclusionReason::ExplicitlyExcluded)
    }));
    assert!(skipped.iter().any(|s| {
        s.host_id == "peer-relay-prot"
            && s.reasons
                .contains(&CandidateExclusionReason::RelayProtected)
    }));
    assert!(
        skipped
            .iter()
            .any(|s| s.host_id == "local-a"
                && s.reasons.contains(&CandidateExclusionReason::SelfHost))
    );
    assert!(skipped.iter().any(|s| {
        s.host_id == "peer-nan"
            && s.reasons
                .contains(&CandidateExclusionReason::InvalidTelemetry)
    }));
    assert!(skipped.iter().any(|s| s.host_id == "peer-excluded "
        && s.reasons.contains(&CandidateExclusionReason::InvalidHostId)));
    assert!(skipped.iter().any(|s| {
        s.host_id == "peer-unknown"
            && s.reasons
                .contains(&CandidateExclusionReason::UnknownPressure)
    }));
}

#[test]
fn prefers_direct_over_relayed_and_breaks_ties_deterministically() {
    let source = snapshot(
        "local-a",
        HostPressureLevel::Critical,
        7,
        8,
        Some(3.0),
        Some(30.0),
    );
    let mut relayed_a = candidate(
        "peer-a",
        HostPressureLevel::Ok,
        1,
        8,
        Some(0.2),
        Some(120.0),
    );
    relayed_a.relayed = true;
    let direct_b = candidate(
        "peer-b",
        HostPressureLevel::Ok,
        1,
        8,
        Some(0.2),
        Some(120.0),
    );

    let decision =
        plan_overload_offload(&source, &[relayed_a, direct_b], &OffloadPolicy::default());
    assert_eq!(decision.target_host_id(), Some("peer-b"));

    // Identical metrics break ties deterministically by ascending host_id regardless of order.
    let tie_z = candidate(
        "peer-z",
        HostPressureLevel::Ok,
        2,
        8,
        Some(0.4),
        Some(100.0),
    );
    let tie_a = candidate(
        "peer-a",
        HostPressureLevel::Ok,
        2,
        8,
        Some(0.4),
        Some(100.0),
    );
    let d1 = plan_overload_offload(
        &source,
        &[tie_z.clone(), tie_a.clone()],
        &OffloadPolicy::default(),
    );
    let d2 = plan_overload_offload(&source, &[tie_a, tie_z], &OffloadPolicy::default());
    assert_eq!(d1.target_host_id(), Some("peer-a"));
    assert_eq!(d2.target_host_id(), Some("peer-a"));
}

#[test]
fn low_scoring_ok_peer_below_margin_does_not_mask_qualifying_elevated_peer() {
    let source = snapshot(
        "local-a",
        HostPressureLevel::Critical,
        4,
        8,
        Some(0.8),
        Some(100.0),
    );
    // Source score = 34.5; busy_ok (relayed) = 50.0 (margin 15.5 < 20.0);
    // idle_elev (direct) = 75.0 (margin 40.5 >= 20.0).
    let mut busy_ok = candidate(
        "peer-busy-ok",
        HostPressureLevel::Ok,
        7,
        8,
        Some(3.8),
        Some(20.0),
    );
    busy_ok.relayed = true;
    let idle_elev = candidate(
        "peer-idle-elev",
        HostPressureLevel::Elevated,
        0,
        8,
        Some(0.0),
        Some(200.0),
    );
    let policy = OffloadPolicy {
        min_health_margin: 20.0,
        allow_elevated_targets: true,
        ..OffloadPolicy::default()
    };

    let decision = plan_overload_offload(&source, &[busy_ok, idle_elev], &policy);
    assert_eq!(decision.target_host_id(), Some("peer-idle-elev"));
}

#[test]
fn handles_overcommitted_source_zero_slots_unknown_load_duplicates_and_serde() {
    let overcommitted = snapshot(
        "local-a",
        HostPressureLevel::Critical,
        12,
        8,
        None,
        Some(50.0),
    );
    let zero_slots_source = snapshot(
        "local-b",
        HostPressureLevel::Critical,
        2,
        0,
        None,
        Some(50.0),
    );
    let peer_known_load = candidate(
        "peer-known",
        HostPressureLevel::Ok,
        0,
        8,
        Some(0.1),
        Some(100.0),
    );
    let peer_none_load = candidate("peer-win", HostPressureLevel::Ok, 0, 8, None, Some(100.0));
    let peer_dup = candidate(
        "peer-known",
        HostPressureLevel::Ok,
        0,
        8,
        Some(0.0),
        Some(200.0),
    );

    let d = plan_overload_offload(
        &overcommitted,
        &[peer_none_load.clone(), peer_known_load.clone(), peer_dup],
        &OffloadPolicy::default(),
    );
    let OffloadDecision::Offload(ref rec) = d else {
        panic!("expected Offload, got {d:?}");
    };
    assert_eq!(rec.target_host_id, "peer-known");
    assert!(rec.skipped.iter().any(|s| s.host_id == "peer-known"
        && s.reasons.contains(&CandidateExclusionReason::DuplicateHost)));

    let d_zero = plan_overload_offload(
        &zero_slots_source,
        &[peer_none_load],
        &OffloadPolicy::default(),
    );
    assert_eq!(d_zero.target_host_id(), Some("peer-win"));

    let json_cand = serde_json::to_string(&peer_known_load).expect("serialize candidate");
    let parsed_cand: OffloadCandidate =
        serde_json::from_str(&json_cand).expect("deserialize candidate");
    assert_eq!(parsed_cand, peer_known_load);

    let json_dec = serde_json::to_string(&d).expect("serialize decision");
    let parsed_dec: OffloadDecision =
        serde_json::from_str(&json_dec).expect("deserialize decision");
    assert_eq!(parsed_dec, d);

    // StayReason uses uniform camelCase field names alongside snake_case `code` tag.
    let stay_dec = OffloadDecision::StayLocal(StayReason::InsufficientHealthMargin {
        source_score: 50.0,
        best_candidate_id: "peer-close".to_owned(),
        best_candidate_score: 55.0,
        observed_margin: 5.0,
        required_margin: 15.0,
        skipped: Vec::new(),
        message: "margin too small".to_owned(),
    });
    let stay_json = serde_json::to_string(&stay_dec).expect("serialize stay decision");
    assert!(stay_json.contains("\"code\":\"insufficient_health_margin\""));
    assert!(stay_json.contains("\"bestCandidateId\":\"peer-close\""));
    assert!(stay_json.contains("\"observedMargin\":5.0"));
    assert!(stay_json.contains("\"requiredMargin\":15.0"));
    let parsed_stay: OffloadDecision =
        serde_json::from_str(&stay_json).expect("deserialize stay decision");
    assert_eq!(parsed_stay, stay_dec);
}

#[test]
fn stays_local_for_policy_guards_invalid_inputs_and_disallowed_target_classes() {
    let ok_source = snapshot(
        "local-a",
        HostPressureLevel::Ok,
        2,
        8,
        Some(0.4),
        Some(100.0),
    );
    let peer = candidate(
        "peer-1",
        HostPressureLevel::Ok,
        0,
        8,
        Some(0.0),
        Some(200.0),
    );
    let d_ok = plan_overload_offload(
        &ok_source,
        std::slice::from_ref(&peer),
        &OffloadPolicy::default(),
    );
    assert!(matches!(
        d_ok,
        OffloadDecision::StayLocal(StayReason::SourceNotOverloaded { .. })
    ));

    let crit_source = snapshot(
        "local-a",
        HostPressureLevel::Critical,
        8,
        8,
        Some(3.0),
        Some(10.0),
    );
    let disabled = OffloadPolicy {
        enabled: false,
        ..OffloadPolicy::default()
    };
    assert!(matches!(
        plan_overload_offload(&crit_source, std::slice::from_ref(&peer), &disabled),
        OffloadDecision::StayLocal(StayReason::PolicyDisabled { .. })
    ));

    let bad_policy = OffloadPolicy {
        min_health_margin: f64::NAN,
        ..OffloadPolicy::default()
    };
    assert!(matches!(
        plan_overload_offload(&crit_source, std::slice::from_ref(&peer), &bad_policy),
        OffloadDecision::StayLocal(StayReason::InvalidPolicy { .. })
    ));

    let bad_source = snapshot(
        "local-a",
        HostPressureLevel::Critical,
        4,
        8,
        Some(-1.0),
        Some(50.0),
    );
    assert!(matches!(
        plan_overload_offload(
            &bad_source,
            std::slice::from_ref(&peer),
            &OffloadPolicy::default(),
        ),
        OffloadDecision::StayLocal(StayReason::InvalidSourceSnapshot { .. })
    ));

    // Even when min_free_gb == 0.0, NaN free_gb must fail closed as InvalidTelemetry.
    let nan_disk_peer = candidate(
        "peer-nan-disk",
        HostPressureLevel::Ok,
        0,
        8,
        Some(0.1),
        Some(f64::NAN),
    );
    let zero_disk_policy = OffloadPolicy {
        min_free_gb: 0.0,
        ..OffloadPolicy::default()
    };
    let d_nan = plan_overload_offload(&crit_source, &[nan_disk_peer], &zero_disk_policy);
    let OffloadDecision::StayLocal(StayReason::AllPeersUnhealthy { skipped, .. }) = d_nan else {
        panic!("expected AllPeersUnhealthy, got {d_nan:?}");
    };
    assert!(
        skipped[0]
            .reasons
            .contains(&CandidateExclusionReason::InvalidTelemetry)
    );

    // Policy flags: trigger_on_elevated = false, allow_relayed = false, allow_elevated_targets = false.
    let elev_source = snapshot(
        "local-a",
        HostPressureLevel::Elevated,
        6,
        8,
        Some(2.0),
        Some(50.0),
    );
    let crit_only = OffloadPolicy {
        trigger_on_elevated: false,
        ..OffloadPolicy::default()
    };
    assert!(matches!(
        plan_overload_offload(&elev_source, &[peer], &crit_only),
        OffloadDecision::StayLocal(StayReason::SourceNotOverloaded { .. })
    ));

    let mut relayed_peer = candidate(
        "peer-relayed",
        HostPressureLevel::Ok,
        0,
        8,
        Some(0.0),
        Some(200.0),
    );
    relayed_peer.relayed = true;
    let elev_peer = candidate(
        "peer-elev",
        HostPressureLevel::Elevated,
        0,
        8,
        Some(0.0),
        Some(200.0),
    );
    let strict_policy = OffloadPolicy {
        allow_relayed: false,
        allow_elevated_targets: false,
        ..OffloadPolicy::default()
    };
    let d_strict = plan_overload_offload(&crit_source, &[relayed_peer, elev_peer], &strict_policy);
    let OffloadDecision::StayLocal(StayReason::AllPeersUnhealthy { skipped, .. }) = d_strict else {
        panic!("expected AllPeersUnhealthy, got {d_strict:?}");
    };
    assert!(skipped.iter().any(|s| {
        s.host_id == "peer-relayed"
            && s.reasons
                .contains(&CandidateExclusionReason::RelayedDisallowed)
    }));
    assert!(skipped.iter().any(|s| {
        s.host_id == "peer-elev"
            && s.reasons
                .contains(&CandidateExclusionReason::ElevatedPressureDisallowed)
    }));
}
