//! Checks a person's signed approval on the machine that will act (human_approval/1).
//!
//! [HumanApprovalGate] signs offers for its own machine, checks the answers, and hands out an [ExecutionPermit] for one
//! call. A caller names the action and its arguments and nothing else: risk, displayed text, secret sink and state
//! revision come from this machine's [ApprovalPolicy], and the permit carries the arguments that were approved.
//!
//! Open offers and leases live in memory. The gate makes a new boot id when it starts, so a restart ends all of them.
//! Offers, answers, lease uses, starts, reported ends and revocations go to the owner's remote-calls.jsonl, and nothing
//! runs when that write fails. Refusals are recorded up to a limit.
//!
//! The methods write to disk and call into the host, so async code runs them on a blocking thread.

mod audit;
mod lease;

use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use goat2_contracts::human_approval::{
    ActionApproval, ActionOffer, ApprovalRequester, ApprovalRiskClass, LEASE_ACTION,
    MAX_APPROVAL_ACTION_CHARS, approval_key_id, canonical_args_hash, check_identifier,
};
use goat2_host_kit::push::sign::{PushSigner, node_id};
use goat2_host_kit::remote_audit::{RemoteAuditLogger, RemoteAuditOutcome};
use goat2_host_kit::util::new_id;
use goat2_host_ports::human_approval::{
    ActionDescription, ActionRequest, ApprovalClock, ApprovalPolicy, ApproverKey, ApproverKeys,
    HumanApprovalError as Refusal,
};
use serde_json::Value;

use audit::Entry;
#[cfg(test)]
use audit::{MAX_RECORDED_REFUSALS, STRANGER_REFUSAL_INTERVAL_MS};
use lease::{ActiveLease, PendingLease};

pub use audit::human_approval_error_to_surface;
pub use lease::{LeaseGrantRequest, LeaseRequest, LeaseStanding, MAX_LEASE_TTL_MS};

/// How long a person has to answer.
pub const OFFER_TTL_MS: i64 = 10 * 60 * 1000;
const MAX_OPEN_OFFERS: usize = 1024;
/// One machine or thread cannot take every place.
const MAX_OPEN_OFFERS_PER_MACHINE: usize = 128;
const MAX_OPEN_OFFERS_PER_THREAD: usize = 16;

pub type OfferSigner = Arc<dyn PushSigner + Send + Sync>;

/// One gate per machine.
pub struct HumanApprovalGate {
    signer: OfferSigner,
    public_key: [u8; 32],
    node_id: String,
    key_id: String,
    boot_id: String,
    approvers: Arc<dyn ApproverKeys>,
    policy: Arc<dyn ApprovalPolicy>,
    clock: Arc<dyn ApprovalClock>,
    audit: RemoteAuditLogger,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    /// By offer id and nonce. Answered offers stay until they expire.
    offers: HashMap<(String, [u8; 16]), IssuedOffer>,
    leases: HashMap<String, ActiveLease>,
    last_stranger_refusal: Option<i64>,
    /// Milliseconds this gate has lived through, and the clocks when it last looked.
    elapsed: i64,
    last_look: Option<(i64, i64)>,
}

struct IssuedOffer {
    machine: String,
    thread_id: String,
    ends: Deadline,
    answered: bool,
    refusals: u8,
    lease: Option<PendingLease>,
}

/// A point on [State::now]'s time line.
#[derive(Clone, Copy)]
struct Deadline(i64);

impl Deadline {
    fn passed(self, now: i64) -> bool {
        now >= self.0
    }
}

/// Permission for one call. It cannot be copied, and [HumanApprovalGate::start] uses it up.
#[must_use]
pub struct ExecutionPermit(Approved);

struct Approved {
    boot_id: String,
    /// Offer id or lease id.
    reference: String,
    request: ActionRequest,
    description: ActionDescription,
    approver: ApproverKey,
    ends: Deadline,
    from_lease: bool,
    revoked: Arc<AtomicBool>,
}

impl std::fmt::Debug for ExecutionPermit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ExecutionPermit")
            .field("reference", &self.0.reference)
            .field("request", &self.0.request)
            .finish_non_exhaustive()
    }
}

/// A call that may run now. Run it with [StartedExecution::args] and end it with [StartedExecution::finish]. One that is
/// dropped leaves a start record without an end.
#[must_use]
pub struct StartedExecution {
    approved: Approved,
    audit: RemoteAuditLogger,
}

impl std::fmt::Debug for StartedExecution {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StartedExecution")
            .field("reference", &self.approved.reference)
            .field("request", &self.approved.request)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExecutionOutcome {
    Succeeded,
    Failed,
}

impl StartedExecution {
    pub fn action(&self) -> &str {
        &self.approved.request.action
    }

    /// The arguments the person approved.
    pub fn args(&self) -> &Value {
        &self.approved.request.args
    }

    /// The write has to fail when the state is no longer at this revision. The gate compared it before the call started
    /// and cannot hold the state still afterwards.
    pub fn state_revision(&self) -> u64 {
        self.approved.description.state_revision
    }

    pub fn sink_digest(&self) -> Option<[u8; 32]> {
        self.approved.description.sink_digest
    }

    /// True once the lease behind this call was revoked. Work with several steps asks before each one.
    pub fn is_revoked(&self) -> bool {
        self.approved.revoked.load(Ordering::SeqCst)
    }

    /// Records how the call ended. An error means the record is missing, and the call has still happened.
    pub fn finish(self, outcome: ExecutionOutcome) -> Result<(), Refusal> {
        let (outcome, code) = match outcome {
            ExecutionOutcome::Succeeded => (RemoteAuditOutcome::Ok, None),
            ExecutionOutcome::Failed => (RemoteAuditOutcome::Error, Some("execution_failed")),
        };
        Entry::of("finish", &self.approved).write(&self.audit, outcome, code)
    }
}

impl HumanApprovalGate {
    pub fn new(
        data_dir: &Path,
        signer: OfferSigner,
        approvers: Arc<dyn ApproverKeys>,
        policy: Arc<dyn ApprovalPolicy>,
        clock: Arc<dyn ApprovalClock>,
    ) -> Self {
        let public_key = signer.public_key();
        Self {
            node_id: node_id(&public_key),
            key_id: approval_key_id(&public_key),
            boot_id: new_id("boot"),
            public_key,
            signer,
            approvers,
            policy,
            clock,
            audit: RemoteAuditLogger::for_data_dir(data_dir),
            state: Mutex::default(),
        }
    }

    /// Signs an offer for one call.
    pub fn issue_offer(
        &self,
        request: &ActionRequest,
        unverified_agent_reason: Option<String>,
    ) -> Result<ActionOffer, Refusal> {
        let args_hash = canonical_args_hash(&request.action, &request.args)?;
        let description = self.describe(&request.action, &request.args)?;
        self.issue(
            &request.requester,
            &request.action,
            args_hash,
            description,
            unverified_agent_reason,
            None,
        )
    }

    fn issue(
        &self,
        requester: &ApprovalRequester,
        action: &str,
        canonical_args_hash: [u8; 32],
        description: ActionDescription,
        unverified_agent_reason: Option<String>,
        lease: Option<PendingLease>,
    ) -> Result<ActionOffer, Refusal> {
        let (ends, expires_at_ms) = self.deadline(OFFER_TTL_MS);
        let mut offer = ActionOffer {
            offer_id: new_id("offer"),
            target_node_id: self.node_id.clone(),
            target_key_id: self.key_id.clone(),
            boot_id: self.boot_id.clone(),
            action: action.to_owned(),
            canonical_args_hash,
            state_revision: description.state_revision,
            risk_class: description.risk_class,
            display_fields: description.display_fields,
            unverified_agent_reason,
            sink_digest: description.sink_digest,
            requester: requester.clone(),
            nonce: rand::random(),
            expires_at_ms,
            signature: Vec::new(),
        };
        offer.validate()?;
        offer.signature = self.signer.sign(&offer.signing_bytes()).to_vec();
        let key = (offer.offer_id.clone(), offer.nonce);
        let machine = requester.machine.clone();
        let thread_id = requester.thread_id.as_str().to_owned();
        {
            let mut state = self.state();
            let now = state.now(&*self.clock);
            state.prune(now);
            let (mut of_machine, mut of_thread) = (0, 0);
            for open in state.offers.values().filter(|o| o.machine == machine) {
                of_machine += 1;
                of_thread += usize::from(open.thread_id == thread_id);
            }
            if state.offers.len() >= MAX_OPEN_OFFERS
                || of_machine >= MAX_OPEN_OFFERS_PER_MACHINE
                || of_thread >= MAX_OPEN_OFFERS_PER_THREAD
            {
                return Err(Refusal::TooManyOpenOffers);
            }
            state.offers.insert(
                key.clone(),
                IssuedOffer {
                    machine,
                    thread_id,
                    ends,
                    answered: false,
                    refusals: 0,
                    lease,
                },
            );
        }
        let entry = Entry::asked("offer", action, &offer.offer_id, requester);
        if let Err(refusal) = entry.write(&self.audit, RemoteAuditOutcome::Ok, None) {
            self.state().offers.remove(&key);
            return Err(refusal);
        }
        Ok(offer)
    }

    /// Turns a person's answer into a permit for the call it was given for. The first answer that verifies uses the
    /// offer up, a rejection included. A call that does not match leaves the offer open.
    pub fn approve(
        &self,
        offer: &ActionOffer,
        approval: &ActionApproval,
        request: ActionRequest,
    ) -> Result<ExecutionPermit, Refusal> {
        self.check_own_offer(offer)
            .inspect_err(|refusal| self.record_unknown(*refusal))?;
        let caller = request.requester.clone();
        self.approve_call(offer, approval, request)
            .inspect_err(|refusal| self.record_offer_refusal(offer, &caller, *refusal))
    }

    fn approve_call(
        &self,
        offer: &ActionOffer,
        approval: &ActionApproval,
        request: ActionRequest,
    ) -> Result<ExecutionPermit, Refusal> {
        let args_hash = canonical_args_hash(&request.action, &request.args)?;
        if request.action != offer.action
            || request.requester != offer.requester
            || args_hash != offer.canonical_args_hash
        {
            return Err(Refusal::RequestMismatch);
        }
        let description = self.describe(&request.action, &request.args)?;
        if description.risk_class != offer.risk_class
            || description.state_revision != offer.state_revision
            || description.sink_digest != offer.sink_digest
            || description.display_fields != offer.display_fields
        {
            return Err(Refusal::StateChanged);
        }
        let approver = self.check_answer(offer, approval)?;
        let (ends, _) = self.use_up(offer)?;
        self.record_answer(offer, approval)?;
        Ok(ExecutionPermit(Approved {
            boot_id: self.boot_id.clone(),
            reference: offer.offer_id.clone(),
            request,
            description,
            approver,
            ends,
            from_lease: false,
            revoked: Arc::default(),
        }))
    }

    /// The last check before the call runs. The start is recorded first, so nothing slow comes between the check and
    /// the call. A refused permit is used up.
    pub fn start(&self, permit: ExecutionPermit) -> Result<StartedExecution, Refusal> {
        let approved = permit.0;
        Entry::of("start", &approved).write(&self.audit, RemoteAuditOutcome::Ok, None)?;
        if let Err(refusal) = self.check_start(&approved) {
            Entry::of("refuse", &approved).write(
                &self.audit,
                RemoteAuditOutcome::Denied,
                Some(refusal.code()),
            )?;
            return Err(refusal);
        }
        Ok(StartedExecution {
            approved,
            audit: self.audit.clone(),
        })
    }

    fn check_start(&self, approved: &Approved) -> Result<(), Refusal> {
        if approved.boot_id != self.boot_id {
            return Err(Refusal::BootMismatch);
        }
        if !approved.approver.has_valid_device_id() {
            return Err(Refusal::ApproverUnknown);
        }
        let key_id = approval_key_id(&approved.approver.public_key);
        if self.approvers.approver_key(&key_id).as_ref() != Some(&approved.approver) {
            return Err(Refusal::ApproverUnknown);
        }
        let request = &approved.request;
        if self.describe(&request.action, &request.args)? != approved.description {
            return Err(Refusal::StateChanged);
        }
        // revoke_lease sets the flag under this lock, so a revocation comes either before this check or after the start.
        let mut state = self.state();
        if approved.revoked.load(Ordering::SeqCst) {
            return Err(Refusal::LeaseRevoked);
        }
        if approved.ends.passed(state.now(&*self.clock)) {
            return Err(if approved.from_lease {
                Refusal::LeaseExpired
            } else {
                Refusal::OfferExpired
            });
        }
        Ok(())
    }

    fn describe(&self, action: &str, args: &Value) -> Result<ActionDescription, Refusal> {
        check_identifier("action", action, MAX_APPROVAL_ACTION_CHARS)?;
        if action == LEASE_ACTION {
            return Err(Refusal::ActionNotApprovable);
        }
        self.policy
            .describe(action, args)
            .ok_or(Refusal::ActionNotApprovable)
    }

    /// Whether this gate signed the offer, by its signature alone.
    fn check_own_offer(&self, offer: &ActionOffer) -> Result<(), Refusal> {
        offer.validate()?;
        if offer.target_node_id != self.node_id || offer.target_key_id != self.key_id {
            return Err(Refusal::WrongTarget);
        }
        if !verified(&self.public_key, &offer.signing_bytes(), &offer.signature) {
            return Err(Refusal::OfferSignatureInvalid);
        }
        if offer.boot_id != self.boot_id {
            return Err(Refusal::BootMismatch);
        }
        Ok(())
    }

    /// The key behind an answer, when that key may answer this offer.
    fn check_answer(
        &self,
        offer: &ActionOffer,
        approval: &ActionApproval,
    ) -> Result<ApproverKey, Refusal> {
        if approval.offer_hash != offer.offer_hash() {
            return Err(Refusal::ApprovalOfferMismatch);
        }
        let key = self
            .approvers
            .approver_key(&approval.approver_key_id)
            .filter(|key| {
                approval_key_id(&key.public_key) == approval.approver_key_id
                    && key.has_valid_device_id()
            })
            .ok_or(Refusal::ApproverUnknown)?;
        if key.public_key == self.public_key {
            return Err(Refusal::SelfApproval);
        }
        if !verified(
            &key.public_key,
            &approval.signing_bytes(),
            &approval.signature,
        ) {
            return Err(Refusal::ApprovalSignatureInvalid);
        }
        if key.uv_method != Some(approval.uv_method) {
            return Err(Refusal::UvMethodMismatch);
        }
        if !approval.uv_method.proves_user_presence() {
            check_unattended_key(offer, &key)?;
        } else if approval.uv_method == goat2_contracts::human_approval::UvMethod::InAppConfirmation
            && (key.device_id == offer.requester.machine || key.device_id == offer.target_node_id)
        {
            // Enforce requester/target device separation for in-app confirmation so a compromised
            // requesting or target host cannot self-confirm its own R2-R4 offer. The one exception has its own name,
            // [LOCAL_APP_DEVICE]: a person's click in the app of this machine about a plan of this machine's agent.
            return Err(Refusal::SelfApproval);
        }
        Ok(key)
    }

    fn use_up(&self, offer: &ActionOffer) -> Result<(Deadline, Option<PendingLease>), Refusal> {
        let mut state = self.state();
        let now = state.now(&*self.clock);
        // Only an expired offer leaves the table, and this gate signed the one at hand.
        let issued = state
            .offers
            .get_mut(&(offer.offer_id.clone(), offer.nonce))
            .ok_or(Refusal::OfferExpired)?;
        if issued.answered {
            return Err(Refusal::OfferReplayed);
        }
        if issued.ends.passed(now) {
            return Err(Refusal::OfferExpired);
        }
        issued.answered = true;
        Ok((issued.ends, issued.lease.clone()))
    }

    /// When something that starts now ends, on the gate's time line and as a date for people.
    fn deadline(&self, ttl_ms: i64) -> (Deadline, i64) {
        let now = self.state().now(&*self.clock);
        let date = self.clock.now_ms().saturating_add(ttl_ms);
        (Deadline(now.saturating_add(ttl_ms)), date)
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl State {
    /// Time since the gate started. It adds whichever clock moved further since the last look: the wall clock counts
    /// sleep, and the monotonic one cannot be set back. A wrong clock can end something early, and never late.
    fn now(&mut self, clock: &dyn ApprovalClock) -> i64 {
        let (wall, monotonic) = (clock.now_ms(), clock.monotonic_ms());
        if let Some((last_wall, last_monotonic)) = self.last_look {
            let moved = wall
                .saturating_sub(last_wall)
                .max(monotonic.saturating_sub(last_monotonic))
                .max(0);
            self.elapsed = self.elapsed.saturating_add(moved);
        }
        self.last_look = Some((wall, monotonic));
        self.elapsed
    }

    fn prune(&mut self, now: i64) {
        let in_use = |flag: &Arc<AtomicBool>| Arc::strong_count(flag) > 1;
        // A lease that is just opening, or whose work outlives it, can still be revoked.
        self.offers.retain(|_, offer| {
            !offer.ends.passed(now) || offer.lease.as_ref().is_some_and(|l| in_use(&l.revoked))
        });
        self.leases
            .retain(|_, lease| !lease.ends.passed(now) || in_use(&lease.revoked));
    }
}

/// A key that signs without asking proves no person. It is enough for the lowest risk, when a person started the work
/// and the key is on another machine than the work.
fn check_unattended_key(offer: &ActionOffer, key: &ApproverKey) -> Result<(), Refusal> {
    if offer.risk_class != ApprovalRiskClass::R1 || offer.requester.origin.is_agent() {
        return Err(Refusal::UserPresenceRequired);
    }
    if !key.has_valid_device_id()
        || key.device_id == offer.requester.machine
        || key.device_id == offer.target_node_id
    {
        return Err(Refusal::SelfApproval);
    }
    Ok(())
}

fn verified(public_key: &[u8; 32], message: &[u8], signature: &[u8]) -> bool {
    ring::signature::UnparsedPublicKey::new(&ring::signature::ED25519, public_key)
        .verify(message, signature)
        .is_ok()
}

#[cfg(test)]
mod tests;
