//! Leases: grants, counters, expiry and revocation.

use super::*;

#[test]
fn a_lease_never_covers_a_secret_sink_or_a_higher_risk() {
    let lab = Lab::new();
    let lease_id = lab.open_lease(2);
    lab.world.twist(|d| d.sink_digest = Some([1; 32]));
    let refusal = lab
        .gate
        .issue_lease_offer(lease_request(1), None)
        .unwrap_err();
    assert_eq!(refusal, Refusal::LeaseNotAllowed);
    let refusal = lab.gate.use_lease(&lease_id, update()).unwrap_err();
    assert_eq!(refusal, Refusal::LeaseNotAllowed);
    lab.world.twist(|d| d.risk_class = ApprovalRiskClass::R3);
    let refusal = lab
        .gate
        .issue_lease_offer(lease_request(1), None)
        .unwrap_err();
    assert_eq!(refusal, Refusal::LeaseNotAllowed);
    let refusal = lab.gate.use_lease(&lease_id, update()).unwrap_err();
    assert_eq!(refusal, Refusal::LeaseNotAllowed);
    lab.world.untwist();
    // The refused calls used nothing up.
    for _ in 0..2 {
        assert!(lab.gate.use_lease(&lease_id, update()).is_ok());
    }
}

#[test]
fn a_lease_counts_its_uses_down() {
    let lab = Lab::new();
    let lease_id = lab.open_lease(2);
    for _ in 0..2 {
        let permit = lab.gate.use_lease(&lease_id, update()).unwrap();
        let started = lab.gate.start(permit).unwrap();
        started.finish(ExecutionOutcome::Succeeded).unwrap();
    }
    let refusal = lab.gate.use_lease(&lease_id, update()).unwrap_err();
    assert_eq!(refusal, Refusal::GrantSpent);
}

#[test]
fn parallel_uses_never_exceed_the_count() {
    let lab = Lab::new();
    let lease_id = lab.open_lease(3);
    let barrier = Barrier::new(8);
    let granted = std::thread::scope(|scope| {
        let tries: Vec<_> = (0..8)
            .map(|_| {
                scope.spawn(|| {
                    barrier.wait();
                    lab.gate.use_lease(&lease_id, update()).is_ok()
                })
            })
            .collect();
        tries
            .into_iter()
            .map(|t| usize::from(t.join().unwrap()))
            .sum::<usize>()
    });
    assert_eq!(granted, 3);
}

#[test]
fn the_person_sees_every_grant_of_a_lease() {
    let lab = Lab::new();
    let (offer, terms) = lab.gate.issue_lease_offer(lease_request(3), None).unwrap();
    assert_eq!(offer.action, LEASE_ACTION);
    assert_eq!(offer.risk_class, ApprovalRiskClass::R2);
    assert_eq!(offer.canonical_args_hash, terms.terms_hash());
    let shown: Vec<_> = offer
        .display_fields
        .iter()
        .map(|f| (&*f.label, &*f.value))
        .collect();
    assert_eq!(
        shown,
        [
            ("Time limit", "1800 seconds"),
            (UPDATE, "up to 3 times: computerUseEnabled")
        ]
    );
}

#[test]
fn a_lease_cannot_be_opened_twice_or_changed() {
    let lab = Lab::new();
    let (offer, lease) = lab.lease(1);
    let mut wider = lease.clone();
    *wider.grants.values_mut().next().unwrap() = 200;
    let mut longer = lease.clone();
    longer.expires_at_ms += 1;
    for changed in [wider, longer] {
        let refusal = lab.gate.accept_lease(&offer, &changed).unwrap_err();
        assert_eq!(refusal, Refusal::LeaseMismatch);
    }
    lab.gate.accept_lease(&offer, &lease).unwrap();
    let _permit = lab.gate.use_lease(&lease.lease_id, update()).unwrap();
    let refusal = lab.gate.accept_lease(&offer, &lease).unwrap_err();
    assert_eq!(refusal, Refusal::OfferReplayed);
    let refusal = lab.gate.use_lease(&lease.lease_id, update()).unwrap_err();
    assert_eq!(refusal, Refusal::GrantSpent);
}

#[test]
fn a_lease_needs_user_presence_and_an_approval() {
    let lab = Lab::new();
    let desk = Device::new(3);
    lab.enroll(&desk, Some(UvMethod::DeviceKey), "desk_1");
    let mut request = lease_request(1);
    request.requester.origin = RequestOrigin::PersonStarted;
    request.grants[0].action = READ.into();
    let (offer, terms) = lab.gate.issue_lease_offer(request, None).unwrap();
    let weak = desk.answer(&offer, HumanApprovalDecision::Approve, UvMethod::DeviceKey);
    let refusal = lab
        .gate
        .accept_lease(&offer, &terms.clone().approved_by(weak));
    assert_eq!(refusal.unwrap_err(), Refusal::UserPresenceRequired);
    let no = lab.phone.answer(
        &offer,
        HumanApprovalDecision::Reject,
        UvMethod::InAppConfirmation,
    );
    let refusal = lab
        .gate
        .accept_lease(&offer, &terms.clone().approved_by(no));
    assert_eq!(refusal.unwrap_err(), Refusal::Rejected);
    let refusal = lab.gate.use_lease(&terms.lease_id, update()).unwrap_err();
    assert_eq!(refusal, Refusal::LeaseNotFound);
}

#[test]
fn a_lease_covers_only_its_run_and_subjects() {
    let lab = Lab::new();
    let lease_id = lab.open_lease(1);
    let mut other_run = update();
    other_run.requester.run_id = "run_2".into();
    let mut other_thread = update();
    other_thread.requester.thread_id = "thr_2".into();
    let mut other_machine = update();
    other_machine.requester.machine = "node_c".into();
    for other in [other_run, other_thread, other_machine] {
        let refusal = lab.gate.use_lease(&lease_id, other).unwrap_err();
        assert_eq!(refusal, Refusal::RequestMismatch);
    }
    let mut other_subject = update();
    other_subject.args["key"] = json!("remoteLiveAccess");
    let refusal = lab.gate.use_lease(&lease_id, other_subject).unwrap_err();
    assert_eq!(refusal, Refusal::GrantMissing);
    let refusal = lab
        .gate
        .use_lease(&lease_id, call(READ, RequestOrigin::Unattended));
    assert_eq!(refusal.unwrap_err(), Refusal::GrantMissing);
    assert!(lab.gate.use_lease(&lease_id, update()).is_ok());
}

#[test]
fn r4_is_never_part_of_a_lease() {
    let lab = Lab::new();
    let mut request = lease_request(1);
    request.grants[0].action = WIPE.into();
    let refusal = lab.gate.issue_lease_offer(request, None).unwrap_err();
    assert_eq!(refusal, Refusal::LeaseNotAllowed);
    let lease_id = lab.open_lease(1);
    let refusal = lab
        .gate
        .use_lease(&lease_id, call(WIPE, RequestOrigin::Unattended));
    assert_eq!(refusal.unwrap_err(), Refusal::LeaseNotAllowed);
}

#[test]
fn an_expired_lease_is_refused() {
    let lab = Lab::new();
    let lease_id = lab.open_lease(3);
    let permit = lab.gate.use_lease(&lease_id, update()).unwrap();
    lab.world.advance(30 * 60 * 1000);
    lab.world.wall.fetch_sub(30 * 60 * 1000, Ordering::SeqCst);
    let refusal = lab.gate.use_lease(&lease_id, update()).unwrap_err();
    assert_eq!(refusal, Refusal::LeaseExpired);
    assert_eq!(lab.gate.start(permit).unwrap_err(), Refusal::LeaseExpired);
    let mut request = lease_request(1);
    request.ttl_ms = MAX_LEASE_TTL_MS + 1;
    assert!(lab.gate.issue_lease_offer(request, None).is_err());
}

#[test]
fn revoking_ends_unused_grants_waiting_permits_and_running_work() {
    let lab = Lab::new();
    let lease_id = lab.open_lease(5);
    let running = lab
        .gate
        .start(lab.gate.use_lease(&lease_id, update()).unwrap())
        .unwrap();
    let waiting = lab.gate.use_lease(&lease_id, update()).unwrap();
    assert!(!running.is_revoked());
    lab.gate.revoke_lease(&lease_id, "phone_1").unwrap();
    assert!(running.is_revoked());
    assert_eq!(lab.gate.start(waiting).unwrap_err(), Refusal::LeaseRevoked);
    let refusal = lab.gate.use_lease(&lease_id, update()).unwrap_err();
    assert_eq!(refusal, Refusal::LeaseRevoked);
    running.finish(ExecutionOutcome::Failed).unwrap();
}

#[test]
fn a_lease_can_be_revoked_before_it_opens_and_after_it_ends() {
    let lab = Lab::new();
    let (offer, lease) = lab.lease(1);
    lab.gate.revoke_lease(&lease.lease_id, "phone_1").unwrap();
    let refusal = lab.gate.accept_lease(&offer, &lease).unwrap_err();
    assert_eq!(refusal, Refusal::LeaseRevoked);
    let refusal = lab
        .gate
        .revoke_lease("lease_unknown", "phone_1")
        .unwrap_err();
    assert_eq!(refusal, Refusal::LeaseNotFound);

    let lease_id = lab.open_lease(1);
    let running = lab
        .gate
        .start(lab.gate.use_lease(&lease_id, update()).unwrap())
        .unwrap();
    lab.world.advance(MAX_LEASE_TTL_MS);
    lab.offer(&update());
    lab.gate.revoke_lease(&lease_id, "phone_1").unwrap();
    assert!(running.is_revoked());
}

/// accept_lease writes to the log between using the offer up and opening the lease, and holds the flag meanwhile.
#[test]
fn a_lease_that_is_opening_can_be_revoked_after_its_offer_expired() {
    let lab = Lab::new();
    let (offer, lease) = lab.lease(1);
    let key = (offer.offer_id.clone(), offer.nonce);
    let (_, pending) = lab.gate.use_up(&offer).unwrap();
    lab.world.advance(OFFER_TTL_MS);
    lab.offer(&update());
    assert!(lab.gate.state().offers.contains_key(&key));
    lab.gate.revoke_lease(&lease.lease_id, "phone_1").unwrap();
    assert!(pending.unwrap().revoked.load(Ordering::SeqCst));
    lab.offer(&update());
    assert!(!lab.gate.state().offers.contains_key(&key));
}
