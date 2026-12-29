use std::sync::Barrier;
use std::sync::atomic::AtomicI64;

use goat2_contracts::human_approval::{
    ApprovalDisplayField, HumanApprovalDecision, RequestOrigin, ScopedTaskLease, UvMethod,
};
use goat2_host_kit::push::sign::SeedSigner;
use goat2_host_kit::remote_audit::{RemoteAuditRecord, remote_audit_log_path};
use serde_json::json;

use super::*;

mod leases;

const UPDATE: &str = "environment.settings_update";
const READ: &str = "thread.rename";
const WIPE: &str = "storage.wipe";
const SECRET: &str = "s3cret-argument-value";

/// The state the policy describes: a revision, and each device enrolled now.
struct World {
    wall: AtomicI64,
    monotonic: AtomicI64,
    revision: AtomicI64,
    keys: Mutex<HashMap<String, ApproverKey>>,
    /// Changes what the policy says about every call.
    twist: Mutex<Option<fn(&mut ActionDescription)>>,
}

impl World {
    fn twist(&self, twist: fn(&mut ActionDescription)) {
        *self.twist.lock().unwrap() = Some(twist);
    }

    fn untwist(&self) {
        *self.twist.lock().unwrap() = None;
    }

    fn advance(&self, ms: i64) {
        self.wall.fetch_add(ms, Ordering::SeqCst);
        self.monotonic.fetch_add(ms, Ordering::SeqCst);
    }
}

impl ApprovalClock for World {
    fn now_ms(&self) -> i64 {
        self.wall.load(Ordering::SeqCst)
    }
    fn monotonic_ms(&self) -> i64 {
        self.monotonic.load(Ordering::SeqCst)
    }
}

impl ApproverKeys for World {
    fn approver_key(&self, key_id: &str) -> Option<ApproverKey> {
        self.keys.lock().unwrap().get(key_id).cloned()
    }
}

impl ApprovalPolicy for World {
    fn describe(&self, action: &str, args: &Value) -> Option<ActionDescription> {
        let risk_class = match action {
            READ => ApprovalRiskClass::R1,
            UPDATE => ApprovalRiskClass::R2,
            "machine.forget" => ApprovalRiskClass::R3,
            WIPE => ApprovalRiskClass::R4,
            _ => return None,
        };
        let subject = args["key"].as_str()?.to_owned();
        let mut description = ActionDescription {
            risk_class,
            display_fields: vec![ApprovalDisplayField {
                label: "Setting".into(),
                value: subject.clone(),
            }],
            subject,
            sink_digest: None,
            state_revision: self.revision.load(Ordering::SeqCst) as u64,
        };
        if let Some(twist) = *self.twist.lock().unwrap() {
            twist(&mut description);
        }
        Some(description)
    }
}

/// A person's device.
struct Device(SeedSigner);

impl Device {
    fn new(seed: u8) -> Self {
        Self(SeedSigner::new(&[seed; 32]))
    }

    fn key_id(&self) -> String {
        approval_key_id(&self.0.public_key())
    }

    fn answer(
        &self,
        offer: &ActionOffer,
        decision: HumanApprovalDecision,
        uv_method: UvMethod,
    ) -> ActionApproval {
        let mut approval = ActionApproval {
            offer_hash: offer.offer_hash(),
            decision,
            approver_key_id: self.key_id(),
            uv_method,
            signature: Vec::new(),
        };
        approval.signature = self.0.sign(&approval.signing_bytes()).to_vec();
        approval
    }

    fn approve(&self, offer: &ActionOffer) -> ActionApproval {
        self.answer(
            offer,
            HumanApprovalDecision::Approve,
            UvMethod::BiometryCurrentSet,
        )
    }
}

struct Lab {
    dir: tempfile::TempDir,
    world: Arc<World>,
    gate: HumanApprovalGate,
    phone: Device,
}

const HOST_SEED: u8 = 1;

impl Lab {
    fn new() -> Self {
        let world = Arc::new(World {
            wall: AtomicI64::new(1_800_000_000_000),
            monotonic: AtomicI64::new(5_000),
            revision: AtomicI64::new(1),
            keys: Mutex::default(),
            twist: Mutex::default(),
        });
        let dir = goat2_host_testkit::private_tempdir();
        let gate = gate(dir.path(), HOST_SEED, &world);
        let lab = Self {
            dir,
            world,
            gate,
            phone: Device::new(2),
        };
        lab.enroll(&lab.phone, Some(UvMethod::BiometryCurrentSet), "phone_1");
        lab
    }

    fn enroll(&self, device: &Device, uv_method: Option<UvMethod>, device_id: &str) {
        let key = ApproverKey {
            public_key: device.0.public_key(),
            uv_method,
            device_id: device_id.into(),
            enrollment: 1,
        };
        self.world.keys.lock().unwrap().insert(device.key_id(), key);
    }

    fn offer(&self, request: &ActionRequest) -> ActionOffer {
        self.gate.issue_offer(request, None).unwrap()
    }

    /// Signs a changed offer again with the host's key, as only the host itself could.
    fn resign(&self, offer: &mut ActionOffer) {
        offer.signature = SeedSigner::new(&[HOST_SEED; 32])
            .sign(&offer.signing_bytes())
            .to_vec();
    }

    fn lease(&self, uses: u8) -> (ActionOffer, ScopedTaskLease) {
        let (offer, terms) = self
            .gate
            .issue_lease_offer(lease_request(uses), None)
            .unwrap();
        let lease = terms.approved_by(self.phone.approve(&offer));
        (offer, lease)
    }

    fn open_lease(&self, uses: u8) -> String {
        let (offer, lease) = self.lease(uses);
        self.gate.accept_lease(&offer, &lease).unwrap();
        lease.lease_id
    }

    fn log(&self) -> String {
        std::fs::read_to_string(remote_audit_log_path(self.dir.path())).unwrap_or_default()
    }

    fn records(&self) -> Vec<RemoteAuditRecord> {
        let log = self.log();
        log.lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }

    fn events(&self) -> Vec<String> {
        let event = |r: &RemoteAuditRecord| {
            let name = r.action.strip_prefix("human_approval.").unwrap();
            name.split('/').next().unwrap().to_owned()
        };
        self.records().iter().map(event).collect()
    }

    /// Makes every later audit write fail.
    fn break_audit(&self) {
        let path = remote_audit_log_path(self.dir.path());
        let _ = std::fs::remove_file(&path);
        std::fs::create_dir_all(&path).unwrap();
    }
}

fn gate(dir: &Path, seed: u8, world: &Arc<World>) -> HumanApprovalGate {
    HumanApprovalGate::new(
        dir,
        Arc::new(SeedSigner::new(&[seed; 32])),
        world.clone(),
        world.clone(),
        world.clone(),
    )
}

fn requester(origin: RequestOrigin) -> ApprovalRequester {
    ApprovalRequester {
        machine: "node_b".into(),
        thread_id: "thr_1".into(),
        run_id: "run_1".into(),
        origin,
    }
}

fn call(action: &str, origin: RequestOrigin) -> ActionRequest {
    ActionRequest {
        requester: requester(origin),
        action: action.into(),
        args: json!({"key": "computerUseEnabled", "value": true, "note": SECRET}),
    }
}

fn update() -> ActionRequest {
    call(UPDATE, RequestOrigin::Unattended)
}

fn lease_request(uses: u8) -> LeaseRequest {
    LeaseRequest {
        requester: requester(RequestOrigin::Unattended),
        plan_hash: [7; 32],
        grants: vec![LeaseGrantRequest {
            action: UPDATE.into(),
            args: update().args,
            uses,
        }],
        ttl_ms: 30 * 60 * 1000,
    }
}

#[test]
fn an_approved_call_runs_once_with_the_approved_arguments() {
    let lab = Lab::new();
    let offer = lab
        .gate
        .issue_offer(&update(), Some("please".into()))
        .unwrap();
    assert_eq!(offer.risk_class, ApprovalRiskClass::R2);
    assert_eq!(offer.display_fields[0].value, "computerUseEnabled");
    assert_eq!(offer.unverified_agent_reason.as_deref(), Some("please"));
    let approval = lab.phone.approve(&offer);
    let permit = lab.gate.approve(&offer, &approval, update()).unwrap();
    let started = lab.gate.start(permit).unwrap();
    assert_eq!(started.action(), UPDATE);
    assert_eq!(started.args(), &update().args);
    assert_eq!(started.state_revision(), 1);
    assert!(!started.is_revoked());
    started.finish(ExecutionOutcome::Succeeded).unwrap();
    assert_eq!(lab.events(), ["offer", "approve", "start", "finish"]);
}

#[test]
fn a_changed_offer_is_refused() {
    let lab = Lab::new();
    let changes: Vec<fn(&mut ActionOffer)> = vec![
        |o| o.display_fields[0].value = "something harmless".into(),
        |o| o.canonical_args_hash[0] ^= 1,
        |o| o.risk_class = ApprovalRiskClass::R1,
        |o| o.state_revision += 1,
        |o| o.expires_at_ms += 60_000,
        |o| o.requester.origin = RequestOrigin::PersonStarted,
        |o| o.nonce[0] ^= 1,
        |o| o.unverified_agent_reason = Some("the owner said yes".into()),
        |o| o.signature[0] ^= 1,
    ];
    for change in changes {
        let mut offer = lab.offer(&update());
        change(&mut offer);
        let approval = lab.phone.approve(&offer);
        let refusal = lab.gate.approve(&offer, &approval, update()).unwrap_err();
        assert_eq!(refusal, Refusal::OfferSignatureInvalid);
    }
}

#[test]
fn a_changed_or_borrowed_answer_is_refused_and_uses_nothing() {
    let lab = Lab::new();
    let offer = lab.offer(&update());
    let good = lab.phone.approve(&offer);
    let refused =
        |approval: &ActionApproval| lab.gate.approve(&offer, approval, update()).unwrap_err();

    let mut other_hash = good.clone();
    other_hash.offer_hash[0] ^= 1;
    assert_eq!(refused(&other_hash), Refusal::ApprovalOfferMismatch);
    let borrowed = lab.phone.approve(&lab.offer(&update()));
    assert_eq!(refused(&borrowed), Refusal::ApprovalOfferMismatch);

    let reject = lab.phone.answer(
        &offer,
        HumanApprovalDecision::Reject,
        UvMethod::BiometryCurrentSet,
    );
    let flipped = ActionApproval {
        decision: HumanApprovalDecision::Approve,
        ..reject
    };
    assert_eq!(refused(&flipped), Refusal::ApprovalSignatureInvalid);

    assert!(lab.gate.approve(&offer, &good, update()).is_ok());
}

#[test]
fn only_an_enrolled_key_can_answer() {
    let lab = Lab::new();
    let offer = lab.offer(&update());
    let stranger = Device::new(9);
    let refusal = lab
        .gate
        .approve(&offer, &stranger.approve(&offer), update());
    assert_eq!(refusal.unwrap_err(), Refusal::ApproverUnknown);

    // The stranger signs and names the enrolled key.
    let mut posing = stranger.approve(&offer);
    posing.approver_key_id = lab.phone.key_id();
    posing.signature = stranger.0.sign(&posing.signing_bytes()).to_vec();
    let refusal = lab.gate.approve(&offer, &posing, update());
    assert_eq!(refusal.unwrap_err(), Refusal::ApprovalSignatureInvalid);

    // A registry that answers with another key than the one asked for.
    let wrong = ApproverKey {
        public_key: stranger.0.public_key(),
        uv_method: Some(UvMethod::BiometryCurrentSet),
        device_id: "phone_9".into(),
        enrollment: 1,
    };
    lab.world
        .keys
        .lock()
        .unwrap()
        .insert(lab.phone.key_id(), wrong);
    let refusal = lab.gate.approve(&offer, &posing, update());
    assert_eq!(refusal.unwrap_err(), Refusal::ApproverUnknown);
}

#[test]
fn a_key_without_user_presence_cannot_approve_r2_r3_or_r4() {
    let lab = Lab::new();
    let desk = Device::new(3);
    lab.enroll(&desk, Some(UvMethod::DeviceKey), "desk_1");
    for action in [UPDATE, "machine.forget", WIPE] {
        for origin in [
            RequestOrigin::PersonStarted,
            RequestOrigin::Unattended,
            RequestOrigin::Unknown,
        ] {
            let request = call(action, origin);
            let offer = lab.offer(&request);
            let honest = desk.answer(&offer, HumanApprovalDecision::Approve, UvMethod::DeviceKey);
            let refusal = lab
                .gate
                .approve(&offer, &honest, request.clone())
                .unwrap_err();
            assert_eq!(refusal, Refusal::UserPresenceRequired);
            // Claiming biometry does not help: the enrolled method counts.
            let refusal = lab
                .gate
                .approve(&offer, &desk.approve(&offer), request.clone());
            assert_eq!(refusal.unwrap_err(), Refusal::UvMethodMismatch);
            assert!(
                lab.gate
                    .approve(&offer, &lab.phone.approve(&offer), request)
                    .is_ok()
            );
        }
    }
}

#[test]
fn a_key_with_no_recorded_method_approves_nothing() {
    let lab = Lab::new();
    let old = Device::new(4);
    lab.enroll(&old, None, "phone_old");
    let request = call(READ, RequestOrigin::PersonStarted);
    let offer = lab.offer(&request);
    for method in [
        UvMethod::DeviceKey,
        UvMethod::BiometryCurrentSet,
        UvMethod::AndroidAuthPerUse,
    ] {
        let approval = old.answer(&offer, HumanApprovalDecision::Approve, method);
        let refusal = lab
            .gate
            .approve(&offer, &approval, request.clone())
            .unwrap_err();
        assert_eq!(refusal, Refusal::UvMethodMismatch);
    }
}

#[test]
fn an_unknown_origin_is_treated_as_an_agent() {
    let lab = Lab::new();
    let desk = Device::new(3);
    lab.enroll(&desk, Some(UvMethod::DeviceKey), "desk_1");
    let answer = |origin| {
        let request = call(READ, origin);
        let offer = lab.offer(&request);
        let approval = desk.answer(&offer, HumanApprovalDecision::Approve, UvMethod::DeviceKey);
        lab.gate.approve(&offer, &approval, request).map(drop)
    };
    assert_eq!(answer(RequestOrigin::PersonStarted), Ok(()));
    assert_eq!(
        answer(RequestOrigin::Unattended),
        Err(Refusal::UserPresenceRequired)
    );
    assert_eq!(
        answer(RequestOrigin::Unknown),
        Err(Refusal::UserPresenceRequired)
    );
    // The origin cannot be improved after the offer was made.
    let offer = lab.offer(&call(READ, RequestOrigin::Unknown));
    let approval = lab.phone.approve(&offer);
    let better = call(READ, RequestOrigin::PersonStarted);
    let refusal = lab.gate.approve(&offer, &approval, better).unwrap_err();
    assert_eq!(refusal, Refusal::RequestMismatch);
    let offers = lab
        .records()
        .into_iter()
        .filter(|r| r.action.contains(".offer/"));
    let roles: Vec<_> = offers.map(|r| r.caller_role).collect();
    assert_eq!(roles, ["person", "agent", "agent", "agent"]);
}

#[test]
fn a_machine_cannot_approve_its_own_request() {
    let lab = Lab::new();
    let request = call(READ, RequestOrigin::PersonStarted);
    // The host's own signing key, enrolled by mistake.
    let host = Device::new(HOST_SEED);
    lab.enroll(&host, Some(UvMethod::BiometryCurrentSet), "phone_2");
    let offer = lab.offer(&request);
    let refusal = lab
        .gate
        .approve(&offer, &host.approve(&offer), request.clone());
    assert_eq!(refusal.unwrap_err(), Refusal::SelfApproval);
    // A key without user presence on the asking or the acting machine.
    let local = Device::new(5);
    for holder in ["node_b".to_owned(), offer.target_node_id.clone()] {
        lab.enroll(&local, Some(UvMethod::DeviceKey), &holder);
        let approval = local.answer(&offer, HumanApprovalDecision::Approve, UvMethod::DeviceKey);
        let refusal = lab.gate.approve(&offer, &approval, request.clone());
        assert_eq!(refusal.unwrap_err(), Refusal::SelfApproval);
    }
}

#[test]
fn an_answer_works_once() {
    let lab = Lab::new();
    let offer = lab.offer(&update());
    let approval = lab.phone.approve(&offer);
    let _permit = lab.gate.approve(&offer, &approval, update()).unwrap();
    let again = lab.gate.approve(&offer, &approval, update()).unwrap_err();
    assert_eq!(again, Refusal::OfferReplayed);
}

#[test]
fn parallel_answers_give_one_permit() {
    let lab = Lab::new();
    let offer = lab.offer(&update());
    let approval = lab.phone.approve(&offer);
    let barrier = Barrier::new(8);
    let granted = std::thread::scope(|scope| {
        let tries: Vec<_> = (0..8)
            .map(|_| {
                scope.spawn(|| {
                    barrier.wait();
                    lab.gate.approve(&offer, &approval, update()).is_ok()
                })
            })
            .collect();
        tries
            .into_iter()
            .map(|t| usize::from(t.join().unwrap()))
            .sum::<usize>()
    });
    assert_eq!(granted, 1);
}

#[test]
fn a_rejection_is_final() {
    let lab = Lab::new();
    let offer = lab.offer(&update());
    let no = lab.phone.answer(
        &offer,
        HumanApprovalDecision::Reject,
        UvMethod::BiometryCurrentSet,
    );
    assert_eq!(
        lab.gate.approve(&offer, &no, update()).unwrap_err(),
        Refusal::Rejected
    );
    let yes = lab.phone.approve(&offer);
    assert_eq!(
        lab.gate.approve(&offer, &yes, update()).unwrap_err(),
        Refusal::OfferReplayed
    );
    assert_eq!(lab.events(), ["offer", "reject", "refuse"]);
}

#[test]
fn either_clock_ends_an_offer() {
    let lab = Lab::new();
    let expired = |offer: &ActionOffer| {
        let approval = lab.phone.approve(offer);
        lab.gate.approve(offer, &approval, update()).unwrap_err()
    };
    let offer = lab.offer(&update());
    lab.world.advance(OFFER_TTL_MS);
    assert_eq!(expired(&offer), Refusal::OfferExpired);
    // Setting the wall clock back does not bring time back.
    let offer = lab.offer(&update());
    lab.world.advance(OFFER_TTL_MS);
    lab.world.wall.fetch_sub(OFFER_TTL_MS, Ordering::SeqCst);
    assert_eq!(expired(&offer), Refusal::OfferExpired);
    // The monotonic clock stands still while the machine sleeps.
    let offer = lab.offer(&update());
    lab.world.wall.fetch_add(OFFER_TTL_MS, Ordering::SeqCst);
    assert_eq!(expired(&offer), Refusal::OfferExpired);
    // Once the wall clock ended it, setting that clock back changes nothing.
    lab.world.wall.fetch_sub(OFFER_TTL_MS, Ordering::SeqCst);
    assert_eq!(expired(&offer), Refusal::OfferExpired);
    // An answered offer that left the table stays unusable after a clock change.
    let offer = lab.offer(&update());
    let approval = lab.phone.approve(&offer);
    let _permit = lab.gate.approve(&offer, &approval, update()).unwrap();
    lab.world.advance(OFFER_TTL_MS);
    lab.offer(&update());
    lab.world.wall.fetch_sub(OFFER_TTL_MS, Ordering::SeqCst);
    assert_eq!(expired(&offer), Refusal::OfferExpired);
}

/// The wall clock jumps a day ahead and back. The machine then sleeps, which only the wall clock counts.
#[test]
fn a_corrected_clock_does_not_stretch_a_deadline() {
    let lab = Lab::new();
    let day = 24 * 60 * 60 * 1000;
    lab.world.wall.fetch_add(day, Ordering::SeqCst);
    lab.offer(&update());
    lab.world.wall.fetch_sub(day, Ordering::SeqCst);
    let offer = lab.offer(&update());
    assert_eq!(offer.expires_at_ms, lab.world.now_ms() + OFFER_TTL_MS);
    let approval = lab.phone.approve(&offer);
    lab.world.wall.fetch_add(OFFER_TTL_MS, Ordering::SeqCst);
    let refusal = lab.gate.approve(&offer, &approval, update()).unwrap_err();
    assert_eq!(refusal, Refusal::OfferExpired);
}

#[test]
fn a_permit_expires_with_its_offer() {
    let lab = Lab::new();
    let offer = lab.offer(&update());
    let permit = lab
        .gate
        .approve(&offer, &lab.phone.approve(&offer), update())
        .unwrap();
    lab.world.advance(OFFER_TTL_MS);
    assert_eq!(lab.gate.start(permit).unwrap_err(), Refusal::OfferExpired);
}

#[test]
fn a_restart_or_another_machine_refuses_the_offer() {
    let lab = Lab::new();
    let offer = lab.offer(&update());
    let approval = lab.phone.approve(&offer);
    let restarted = gate(lab.dir.path(), HOST_SEED, &lab.world);
    let refusal = restarted.approve(&offer, &approval, update()).unwrap_err();
    assert_eq!(refusal, Refusal::BootMismatch);
    let other = gate(lab.dir.path(), 8, &lab.world);
    let refusal = other.approve(&offer, &approval, update()).unwrap_err();
    assert_eq!(refusal, Refusal::WrongTarget);
    let permit = lab.gate.approve(&offer, &approval, update()).unwrap();
    assert_eq!(restarted.start(permit).unwrap_err(), Refusal::BootMismatch);
}

#[test]
fn an_offer_signed_outside_the_gate_is_refused() {
    let lab = Lab::new();
    let mut offer = lab.offer(&update());
    offer.offer_id = "offer_made_elsewhere".into();
    lab.resign(&mut offer);
    let refusal = lab
        .gate
        .approve(&offer, &lab.phone.approve(&offer), update());
    assert_eq!(refusal.unwrap_err(), Refusal::OfferExpired);
}

#[test]
fn another_call_than_the_offered_one_is_refused_and_leaves_the_offer_open() {
    let lab = Lab::new();
    let offer = lab.offer(&update());
    let approval = lab.phone.approve(&offer);
    let mut others = vec![
        update(),
        update(),
        update(),
        call(READ, RequestOrigin::Unattended),
    ];
    others[0].args["value"] = json!(false);
    others[1].requester.thread_id = "thr_2".into();
    others[2].requester.run_id = "run_2".into();
    for other in others {
        let refusal = lab.gate.approve(&offer, &approval, other).unwrap_err();
        assert_eq!(refusal, Refusal::RequestMismatch);
    }
    assert!(lab.gate.approve(&offer, &approval, update()).is_ok());
}

#[test]
fn a_state_change_stops_the_call_before_and_after_the_answer() {
    let lab = Lab::new();
    let offer = lab.offer(&update());
    lab.world.revision.store(2, Ordering::SeqCst);
    let refusal = lab
        .gate
        .approve(&offer, &lab.phone.approve(&offer), update());
    assert_eq!(refusal.unwrap_err(), Refusal::StateChanged);

    let offer = lab.offer(&update());
    let permit = lab
        .gate
        .approve(&offer, &lab.phone.approve(&offer), update())
        .unwrap();
    lab.world.revision.store(3, Ordering::SeqCst);
    assert_eq!(lab.gate.start(permit).unwrap_err(), Refusal::StateChanged);
}

/// Risk, sink and displayed text are what the person agreed to. A target that now says something else asks again.
#[test]
fn a_call_that_is_described_differently_now_is_refused() {
    let changes: [fn(&mut ActionDescription); 4] = [
        |d| d.risk_class = ApprovalRiskClass::R3,
        |d| d.sink_digest = Some([1; 32]),
        |d| d.display_fields[0].value.push('!'),
        |d| d.state_revision += 1,
    ];
    for change in changes {
        let lab = Lab::new();
        let offer = lab.offer(&update());
        let approval = lab.phone.approve(&offer);
        lab.world.twist(change);
        let refusal = lab.gate.approve(&offer, &approval, update()).unwrap_err();
        assert_eq!(refusal, Refusal::StateChanged);
        lab.world.untwist();
        let permit = lab.gate.approve(&offer, &approval, update()).unwrap();
        lab.world.twist(change);
        assert_eq!(lab.gate.start(permit).unwrap_err(), Refusal::StateChanged);
    }
}

#[test]
fn a_removed_or_paired_again_device_stops_its_permits() {
    let lab = Lab::new();
    let permit = || {
        let offer = lab.offer(&update());
        lab.gate
            .approve(&offer, &lab.phone.approve(&offer), update())
            .unwrap()
    };
    let (removed, paired_again) = (permit(), permit());
    let mut key = lab
        .world
        .keys
        .lock()
        .unwrap()
        .remove(&lab.phone.key_id())
        .unwrap();
    assert_eq!(
        lab.gate.start(removed).unwrap_err(),
        Refusal::ApproverUnknown
    );
    key.enrollment += 1;
    lab.world
        .keys
        .lock()
        .unwrap()
        .insert(lab.phone.key_id(), key);
    assert_eq!(
        lab.gate.start(paired_again).unwrap_err(),
        Refusal::ApproverUnknown
    );
}

#[test]
fn an_action_the_machine_does_not_list_gets_no_offer() {
    let lab = Lab::new();
    for action in ["shell.run", LEASE_ACTION] {
        let refusal = lab
            .gate
            .issue_offer(&call(action, RequestOrigin::PersonStarted), None);
        assert_eq!(refusal.unwrap_err(), Refusal::ActionNotApprovable);
    }
}

#[test]
fn one_thread_cannot_fill_the_table() {
    let lab = Lab::new();
    for _ in 0..MAX_OPEN_OFFERS_PER_THREAD {
        lab.offer(&update());
    }
    let refusal = lab.gate.issue_offer(&update(), None).unwrap_err();
    assert_eq!(refusal, Refusal::TooManyOpenOffers);
    let mut other = update();
    other.requester.thread_id = "thr_2".into();
    lab.offer(&other);
    lab.world.advance(OFFER_TTL_MS);
    lab.offer(&update());
}

#[test]
fn one_machine_cannot_fill_the_table() {
    let lab = Lab::new();
    let ask = |machine: &str, thread: usize| {
        let mut request = update();
        request.requester.machine = machine.into();
        request.requester.thread_id = format!("thr_{thread}").into();
        lab.gate.issue_offer(&request, None).map(drop)
    };
    for index in 0..MAX_OPEN_OFFERS_PER_MACHINE {
        ask("node_b", index).unwrap();
    }
    assert_eq!(ask("node_b", 999), Err(Refusal::TooManyOpenOffers));
    assert_eq!(ask("node_c", 0), Ok(()));
}

#[test]
fn nothing_runs_without_an_audit_record() {
    let lab = Lab::new();
    let offer = lab.offer(&update());
    let approval = lab.phone.approve(&offer);
    let lease_id = lab.open_lease(2);
    let waiting = lab.gate.use_lease(&lease_id, update()).unwrap();
    lab.break_audit();
    let broken = Refusal::AuditUnavailable;
    assert_eq!(lab.gate.issue_offer(&update(), None).unwrap_err(), broken);
    assert_eq!(
        lab.gate.approve(&offer, &approval, update()).unwrap_err(),
        broken
    );
    assert_eq!(lab.gate.use_lease(&lease_id, update()).unwrap_err(), broken);
    assert_eq!(lab.gate.start(waiting).unwrap_err(), broken);
    // Revoking still takes effect.
    assert_eq!(
        lab.gate.revoke_lease(&lease_id, "phone_1").unwrap_err(),
        broken
    );
    let refusal = lab.gate.use_lease(&lease_id, update()).unwrap_err();
    assert_eq!(refusal, Refusal::LeaseRevoked);
}

#[test]
fn the_log_names_each_step_and_holds_no_request_text() {
    let lab = Lab::new();
    let reason = "agent words that stay out of the log";
    let offer = lab
        .gate
        .issue_offer(&update(), Some(reason.into()))
        .unwrap();
    let permit = lab
        .gate
        .approve(&offer, &lab.phone.approve(&offer), update())
        .unwrap();
    lab.gate
        .start(permit)
        .unwrap()
        .finish(ExecutionOutcome::Failed)
        .unwrap();
    let lease_id = lab.open_lease(1);
    lab.gate.revoke_lease(&lease_id, "phone_1").unwrap();
    let mut forged = lab.offer(&update());
    forged.offer_id = "text_from_a_forged_offer".into();
    let _ = lab
        .gate
        .approve(&forged, &lab.phone.approve(&forged), update());

    let log = lab.log();
    for text in [
        SECRET,
        reason,
        "computerUseEnabled",
        "text_from_a_forged_offer",
    ] {
        assert!(!log.contains(text), "{text} is in the log");
    }
    let records = lab.records();
    assert_eq!(
        records[0].action,
        format!("human_approval.offer/{UPDATE}/{}", offer.offer_id)
    );
    assert_eq!(records[0].caller_node_id, "node:node_b");
    assert_eq!(records[0].target_thread_id.as_deref(), Some("thr_1"));
    assert_eq!(
        records[1].caller_node_id,
        format!("key:{}", lab.phone.key_id())
    );
    assert_eq!(records[1].caller_role, "biometry_current_set");
    assert_eq!(records[3].error_code.as_deref(), Some("execution_failed"));
    assert_eq!(
        lab.events(),
        [
            "offer", "approve", "start", "finish", "offer", "approve", "lease", "revoke", "offer",
            "refuse"
        ]
    );
}

#[test]
fn repeated_refusals_do_not_flood_the_log() {
    let lab = Lab::new();
    let offer = lab.offer(&update());
    let stranger = Device::new(9);
    let mut forged = offer.clone();
    forged.signature[0] ^= 1;
    for _ in 0..40 {
        let _ = lab
            .gate
            .approve(&offer, &stranger.approve(&offer), update());
        let _ = lab
            .gate
            .approve(&forged, &lab.phone.approve(&forged), update());
        let _ = lab.gate.use_lease("lease_unknown", update());
    }
    let refused = lab.events().iter().filter(|e| *e == "refuse").count();
    assert_eq!(refused, usize::from(MAX_RECORDED_REFUSALS) + 1);
    lab.world.advance(STRANGER_REFUSAL_INTERVAL_MS);
    let _ = lab.gate.use_lease("lease_unknown", update());
    assert_eq!(
        lab.events().iter().filter(|e| *e == "refuse").count(),
        refused + 1
    );
}

#[test]
fn a_refused_stranger_is_recorded_under_its_own_name() {
    let lab = Lab::new();
    let lease_id = lab.open_lease(1);
    let mut stranger = update();
    stranger.requester.machine = "node_c".into();
    for _ in 0..20 {
        let _ = lab.gate.use_lease(&lease_id, stranger.clone());
    }
    let mut other_subject = update();
    other_subject.args["key"] = json!("remoteLiveAccess");
    let _ = lab.gate.use_lease(&lease_id, other_subject);
    let refused: Vec<_> = lab
        .records()
        .into_iter()
        .filter(|r| r.outcome == RemoteAuditOutcome::Denied)
        .map(|r| r.caller_node_id)
        .collect();
    assert_eq!(refused, ["node:node_c", "node:node_b"]);
}

#[test]
fn an_id_the_log_would_drop_stops_the_offer() {
    let lab = Lab::new();
    let mut request = update();
    request.requester.thread_id = "eyJhbGciOi".into();
    let refusal = lab.gate.issue_offer(&request, None).unwrap_err();
    assert_eq!(refusal, Refusal::AuditUnavailable);
    // A node id may begin like a token by chance.
    let mut request = update();
    request.requester.machine = "eyjabcdefghijklmnopqrstuvw".into();
    assert!(lab.gate.issue_offer(&request, None).is_ok());
}

#[test]
fn debug_output_and_errors_hold_no_arguments() {
    let lab = Lab::new();
    let offer = lab.offer(&update());
    let permit = lab
        .gate
        .approve(&offer, &lab.phone.approve(&offer), update())
        .unwrap();
    assert!(!format!("{permit:?}").contains(SECRET));
    let started = lab.gate.start(permit).unwrap();
    assert!(!format!("{started:?}").contains(SECRET));
    assert!(!format!("{:?}", lease_request(1)).contains(SECRET));

    let surface = human_approval_error_to_surface(Refusal::UserPresenceRequired);
    let wire = serde_json::to_value(&surface).unwrap();
    assert_eq!(wire["error"]["code"], "permission_denied");
    assert_eq!(wire["error"]["reason"], "approval_user_presence_required");
    assert_eq!(wire["error"]["retryable"], false);
}

#[test]
fn empty_or_blank_device_id_is_refused_fail_closed() {
    for bad_device_id in ["", "   ", " node_b "] {
        let lab = Lab::new();
        let blank_unattended = Device::new(41);
        lab.enroll(&blank_unattended, Some(UvMethod::DeviceKey), bad_device_id);
        let blank_bio = Device::new(42);
        lab.enroll(
            &blank_bio,
            Some(UvMethod::BiometryCurrentSet),
            bad_device_id,
        );

        let mut r1 = call(READ, RequestOrigin::PersonStarted);
        r1.requester.machine = "node_b".into();
        let r1_offer = lab.offer(&r1);
        let r1_err = lab
            .gate
            .approve(
                &r1_offer,
                &blank_unattended.answer(
                    &r1_offer,
                    HumanApprovalDecision::Approve,
                    UvMethod::DeviceKey,
                ),
                r1.clone(),
            )
            .unwrap_err();
        assert_eq!(
            r1_err,
            Refusal::ApproverUnknown,
            "blank device_id '{bad_device_id}' must fail closed in check_answer for DeviceKey"
        );

        let r2 = update();
        let r2_offer = lab.offer(&r2);
        let r2_err = lab
            .gate
            .approve(&r2_offer, &blank_bio.approve(&r2_offer), r2)
            .unwrap_err();
        assert_eq!(
            r2_err,
            Refusal::ApproverUnknown,
            "blank device_id '{bad_device_id}' must fail closed in check_answer for BiometryCurrentSet"
        );

        // Defense-in-depth: check_unattended_key itself also refuses empty/blank device_id.
        let bad_key = ApproverKey {
            public_key: blank_unattended.0.public_key(),
            uv_method: Some(UvMethod::DeviceKey),
            device_id: bad_device_id.into(),
            enrollment: 1,
        };
        assert_eq!(
            check_unattended_key(&r1_offer, &bad_key),
            Err(Refusal::SelfApproval),
            "check_unattended_key must fail closed for '{bad_device_id}'"
        );
    }
}

#[test]
fn protected_settings_policy_prep_classifies_cua_enable_and_remote_live_access_as_r2() {
    let policy = ProtectedSettingsApprovalPolicy::new(|| 19);
    // Turning computerUseEnabled off stays outside R2 approval (open to agents per DECISIONS.md).
    assert!(
        policy
            .describe(
                SETTINGS_UPDATE_ACTION,
                &json!({"patch": {"computerUseEnabled": false}})
            )
            .is_none()
    );
    let cua = policy
        .describe(
            SETTINGS_UPDATE_ACTION,
            &json!({"patch": {"computerUseEnabled": true}}),
        )
        .expect("enabling computer use is R2");
    assert_eq!(cua.risk_class, ApprovalRiskClass::R2);
    assert_eq!(cua.state_revision, 19);

    let live = policy
        .describe(
            SETTINGS_UPDATE_ACTION,
            &json!({"patch": {"remoteLiveAccess": {"desktop": "view", "browser": "off"}}}),
        )
        .expect("changing remoteLiveAccess is R2");
    assert_eq!(live.risk_class, ApprovalRiskClass::R2);
    assert_eq!(live.state_revision, 19);

    // P2-9: mixed patches carrying unshown keys are refused so no setting is approved unseen.
    assert!(
        policy
            .describe(
                SETTINGS_UPDATE_ACTION,
                &json!({"patch": {"computerUseEnabled": true, "promptSuggestions": false}}),
            )
            .is_none()
    );
}

#[test]
fn in_app_confirmation_on_unlocked_paired_device_approves_r2_to_r4_without_biometry() {
    let lab = Lab::new();
    let paired_phone = Device::new(55);
    lab.enroll(&paired_phone, Some(UvMethod::InAppConfirmation), "phone_55");

    for action in [UPDATE, "machine.forget", WIPE] {
        let req = call(action, RequestOrigin::Unattended);
        let offer = lab.offer(&req);
        let approval = paired_phone.answer(
            &offer,
            HumanApprovalDecision::Approve,
            UvMethod::InAppConfirmation,
        );
        let permit = lab
            .gate
            .approve(&offer, &approval, req)
            .expect("in_app_confirmation satisfies R2..R4 user presence");
        let started = lab.gate.start(permit).unwrap();
        started.finish(ExecutionOutcome::Succeeded).unwrap();
    }

    // P2-8: InAppConfirmation from the requesting or target device MUST be refused (SelfApproval).
    let req = call(UPDATE, RequestOrigin::Unattended);
    let offer = lab.offer(&req);
    let same_requester = Device::new(56);
    lab.enroll(
        &same_requester,
        Some(UvMethod::InAppConfirmation),
        &offer.requester.machine,
    );
    let self_approval = same_requester.answer(
        &offer,
        HumanApprovalDecision::Approve,
        UvMethod::InAppConfirmation,
    );
    assert_eq!(
        lab.gate.approve(&offer, &self_approval, req).unwrap_err(),
        Refusal::SelfApproval
    );

    let req2 = call(UPDATE, RequestOrigin::Unattended);
    let offer2 = lab.offer(&req2);
    let same_target = Device::new(57);
    lab.enroll(
        &same_target,
        Some(UvMethod::InAppConfirmation),
        &offer2.target_node_id,
    );
    let target_approval = same_target.answer(
        &offer2,
        HumanApprovalDecision::Approve,
        UvMethod::InAppConfirmation,
    );
    assert_eq!(
        lab.gate
            .approve(&offer2, &target_approval, req2)
            .unwrap_err(),
        Refusal::SelfApproval
    );
}
