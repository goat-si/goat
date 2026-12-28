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

use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use goat2_contracts::human_approval::{
    ActionApproval, ActionOffer, ApprovalDisplayField, ApprovalFormatError, ApprovalRequester,
    ApprovalRiskClass, HumanApprovalDecision, LEASE_ACTION, LeaseKey, LeaseTerms,
    MAX_APPROVAL_ACTION_CHARS, MAX_LEASE_GRANTS, ScopedTaskLease, approval_key_id,
    canonical_args_hash, check_identifier,
};
use goat2_host_kit::push::sign::{PushSigner, node_id};
use goat2_host_kit::remote_audit::{
    RemoteAuditInput, RemoteAuditLogger, RemoteAuditOutcome, RemoteAuditSurface,
};
use goat2_host_kit::util::new_id;
use goat2_host_ports::human_approval::{
    ActionDescription, ActionRequest, ApprovalClock, ApprovalPolicy, ApproverKey, ApproverKeys,
    HumanApprovalError as Refusal,
};
use serde_json::{Value, json};

use crate::api::{ErrorCode, SurfaceError, SurfaceResult};

/// How long a person has to answer.
pub const OFFER_TTL_MS: i64 = 10 * 60 * 1000;
/// Longest a lease can last.
pub const MAX_LEASE_TTL_MS: i64 = 60 * 60 * 1000;
const MAX_OPEN_OFFERS: usize = 1024;
/// One machine or thread cannot take every place.
const MAX_OPEN_OFFERS_PER_MACHINE: usize = 128;
const MAX_OPEN_OFFERS_PER_THREAD: usize = 16;
/// Refusals recorded for one offer or lease, so repeated bad answers cannot push older records out of the log.
const MAX_RECORDED_REFUSALS: u8 = 8;
/// Refusals of a caller the offer or lease was not made for, or of something this gate did not make, share one record
/// per minute.
const STRANGER_REFUSAL_INTERVAL_MS: i64 = 60 * 1000;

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

#[derive(Clone)]
struct PendingLease {
    lease_id: String,
    ends: Deadline,
    /// The risk each grant had when the person was asked.
    risks: BTreeMap<LeaseKey, ApprovalRiskClass>,
    revoked: Arc<AtomicBool>,
}

struct ActiveLease {
    requester: ApprovalRequester,
    approver: ApproverKey,
    remaining: BTreeMap<LeaseKey, u8>,
    risks: BTreeMap<LeaseKey, ApprovalRiskClass>,
    ends: Deadline,
    revoked: Arc<AtomicBool>,
    refusals: u8,
}

/// A point on [State::now]'s time line.
#[derive(Clone, Copy)]
struct Deadline(i64);

impl Deadline {
    fn passed(self, now: i64) -> bool {
        now >= self.0
    }
}

/// A set of calls one person's answer should cover.
#[derive(Debug, Clone)]
pub struct LeaseRequest {
    pub requester: ApprovalRequester,
    pub plan_hash: [u8; 32],
    pub grants: Vec<LeaseGrantRequest>,
    pub ttl_ms: i64,
}

#[derive(Clone)]
pub struct LeaseGrantRequest {
    pub action: String,
    /// An example of the call. The policy takes the subject of the grant from it.
    pub args: Value,
    pub uses: u8,
}

impl std::fmt::Debug for LeaseGrantRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LeaseGrantRequest")
            .field("action", &self.action)
            .field("uses", &self.uses)
            .finish_non_exhaustive()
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

/// One line of the audit log. It has no place for arguments, displayed text or the agent's reason.
struct Entry<'a> {
    event: &'static str,
    action: &'a str,
    /// Offer id or lease id.
    reference: &'a str,
    /// `node:`, `key:` or `by:` and an id. The log refuses ids that look like a token, which a bare node id can.
    caller: String,
    role: &'a str,
    thread_id: Option<&'a str>,
}

impl<'a> Entry<'a> {
    fn asked(
        event: &'static str,
        action: &'a str,
        reference: &'a str,
        by: &'a ApprovalRequester,
    ) -> Self {
        Self {
            event,
            action,
            reference,
            caller: format!("node:{}", by.machine),
            role: if by.origin.is_agent() {
                "agent"
            } else {
                "person"
            },
            thread_id: Some(by.thread_id.as_str()),
        }
    }

    fn of(event: &'static str, approved: &'a Approved) -> Self {
        Self::asked(
            event,
            &approved.request.action,
            &approved.reference,
            &approved.request.requester,
        )
    }

    fn write(
        &self,
        log: &RemoteAuditLogger,
        outcome: RemoteAuditOutcome,
        code: Option<&str>,
    ) -> Result<(), Refusal> {
        let input = RemoteAuditInput {
            surface: RemoteAuditSurface::ThreadDispatch,
            caller_node_id: self.caller.clone(),
            caller_role: self.role.to_owned(),
            action: format!(
                "human_approval.{}/{}/{}",
                self.event, self.action, self.reference
            ),
            target_thread_id: self.thread_id.map(str::to_owned),
            target_project_id: None,
            outcome,
            error_code: code.map(str::to_owned),
        };
        let wanted = input.clone();
        let written = log.record(input).map_err(|error| {
            tracing::warn!(kind = ?error.kind(), "human approval audit record could not be written");
            Refusal::AuditUnavailable
        })?;
        // The log replaces an identifier it does not accept. Such a record proves nothing about this call.
        if written.action != wanted.action
            || written.caller_node_id != wanted.caller_node_id
            || written.target_thread_id != wanted.target_thread_id
        {
            return Err(Refusal::AuditUnavailable);
        }
        Ok(())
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

    /// Signs an offer for a lease. The person sees one line for each grant, written here from the grants themselves.
    pub fn issue_lease_offer(
        &self,
        request: LeaseRequest,
        unverified_agent_reason: Option<String>,
    ) -> Result<(ActionOffer, LeaseTerms), Refusal> {
        if request.ttl_ms <= 0 || request.ttl_ms > MAX_LEASE_TTL_MS {
            return Err(Refusal::Format(ApprovalFormatError("ttlMs")));
        }
        if request.grants.len() > MAX_LEASE_GRANTS {
            return Err(Refusal::Format(ApprovalFormatError("grants")));
        }
        let mut risk_class = ApprovalRiskClass::R2;
        let mut grants = BTreeMap::new();
        let mut risks = BTreeMap::new();
        for grant in &request.grants {
            canonical_args_hash(&grant.action, &grant.args)?;
            let described = self.describe(&grant.action, &grant.args)?;
            if !fits_a_lease(&described) {
                return Err(Refusal::LeaseNotAllowed);
            }
            risk_class = risk_class.max(described.risk_class);
            let key = self.lease_key(&grant.action, described.subject);
            risks.insert(key.clone(), described.risk_class);
            if grants.insert(key, grant.uses).is_some() {
                return Err(Refusal::Format(ApprovalFormatError("grants")));
            }
        }
        let (ends, expires_at_ms) = self.deadline(request.ttl_ms);
        let terms = LeaseTerms {
            lease_id: new_id("lease"),
            plan_hash: request.plan_hash,
            thread_id: request.requester.thread_id.clone(),
            run_id: request.requester.run_id.clone(),
            grants,
            expires_at_ms,
        };
        terms.validate()?;
        let mut display_fields = vec![ApprovalDisplayField {
            label: "Time limit".into(),
            value: format!("{} seconds", (request.ttl_ms + 999) / 1000),
        }];
        display_fields.extend(terms.grants.iter().map(|(key, uses)| ApprovalDisplayField {
            label: key.action.clone(),
            // The count comes first, where no subject can push it out of sight.
            value: format!("up to {uses} times: {}", key.subject),
        }));
        let description = ActionDescription {
            risk_class,
            subject: terms.lease_id.clone(),
            display_fields,
            sink_digest: None,
            // A lease changes no state itself. Each call under it is compared with the state it changes.
            state_revision: 0,
        };
        let pending = PendingLease {
            lease_id: terms.lease_id.clone(),
            ends,
            risks,
            revoked: Arc::default(),
        };
        let offer = self.issue(
            &request.requester,
            LEASE_ACTION,
            terms.terms_hash(),
            description,
            unverified_agent_reason,
            Some(pending),
        )?;
        Ok((offer, terms))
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

    /// Opens a lease the person approved. The offer is used up, so its counters cannot be filled again.
    pub fn accept_lease(
        &self,
        offer: &ActionOffer,
        lease: &ScopedTaskLease,
    ) -> Result<(), Refusal> {
        self.check_own_offer(offer)
            .inspect_err(|refusal| self.record_unknown(*refusal))?;
        self.open_lease(offer, lease)
            .inspect_err(|refusal| self.record_offer_refusal(offer, &offer.requester, *refusal))
    }

    fn open_lease(&self, offer: &ActionOffer, lease: &ScopedTaskLease) -> Result<(), Refusal> {
        let terms = lease.terms();
        terms.validate()?;
        if offer.action != LEASE_ACTION || offer.canonical_args_hash != terms.terms_hash() {
            return Err(Refusal::LeaseMismatch);
        }
        let approver = self.check_answer(offer, &lease.approver_sig)?;
        let (_, pending) = self.use_up(offer)?;
        let pending = pending.ok_or(Refusal::LeaseMismatch)?;
        self.record_answer(offer, &lease.approver_sig)?;
        Entry::asked("lease", LEASE_ACTION, &pending.lease_id, &offer.requester).write(
            &self.audit,
            RemoteAuditOutcome::Ok,
            None,
        )?;
        let mut state = self.state();
        if pending.revoked.load(Ordering::SeqCst) {
            return Err(Refusal::LeaseRevoked);
        }
        if pending.ends.passed(state.now(&*self.clock)) {
            return Err(Refusal::LeaseExpired);
        }
        let key = (offer.offer_id.clone(), offer.nonce);
        if let Some(issued) = state.offers.get_mut(&key) {
            issued.lease = None;
        }
        state.leases.insert(
            pending.lease_id,
            ActiveLease {
                requester: offer.requester.clone(),
                approver,
                remaining: terms.grants,
                risks: pending.risks,
                ends: pending.ends,
                revoked: pending.revoked,
                refusals: 0,
            },
        );
        Ok(())
    }

    /// Takes one use of a lease for a call of the same machine, thread and run. The use is gone even when the call does
    /// not start.
    pub fn use_lease(
        &self,
        lease_id: &str,
        request: ActionRequest,
    ) -> Result<ExecutionPermit, Refusal> {
        let caller = request.requester.clone();
        self.take_use(lease_id, request)
            .inspect_err(|refusal| self.record_lease_refusal(lease_id, &caller, *refusal))
    }

    fn take_use(&self, lease_id: &str, request: ActionRequest) -> Result<ExecutionPermit, Refusal> {
        // Also refuses arguments that are too large to have been approved.
        canonical_args_hash(&request.action, &request.args)?;
        let description = self.describe(&request.action, &request.args)?;
        if !fits_a_lease(&description) {
            return Err(Refusal::LeaseNotAllowed);
        }
        let key = self.lease_key(&request.action, description.subject.clone());
        let approved = {
            let mut state = self.state();
            let now = state.now(&*self.clock);
            let lease = state
                .leases
                .get_mut(lease_id)
                .ok_or(Refusal::LeaseNotFound)?;
            if lease.revoked.load(Ordering::SeqCst) {
                return Err(Refusal::LeaseRevoked);
            }
            if lease.ends.passed(now) {
                return Err(Refusal::LeaseExpired);
            }
            if lease.requester != request.requester {
                return Err(Refusal::RequestMismatch);
            }
            if lease
                .risks
                .get(&key)
                .is_some_and(|approved| description.risk_class > *approved)
            {
                return Err(Refusal::StateChanged);
            }
            let uses = lease.remaining.get_mut(&key).ok_or(Refusal::GrantMissing)?;
            *uses = uses.checked_sub(1).ok_or(Refusal::GrantSpent)?;
            Approved {
                boot_id: self.boot_id.clone(),
                reference: lease_id.to_owned(),
                request,
                description,
                approver: lease.approver.clone(),
                ends: lease.ends,
                from_lease: true,
                revoked: Arc::clone(&lease.revoked),
            }
        };
        Entry::of("use", &approved).write(&self.audit, RemoteAuditOutcome::Ok, None)?;
        Ok(ExecutionPermit(approved))
    }

    /// Ends a lease now, also one the person has not answered yet. No permit of it starts afterwards, and work that is
    /// running sees [StartedExecution::is_revoked]. An audit error does not undo the revocation.
    pub fn revoke_lease(&self, lease_id: &str, revoked_by: &str) -> Result<(), Refusal> {
        {
            let mut state = self.state();
            let mut found = false;
            for pending in state.offers.values().filter_map(|o| o.lease.as_ref()) {
                if pending.lease_id == lease_id {
                    pending.revoked.store(true, Ordering::SeqCst);
                    found = true;
                }
            }
            if let Some(lease) = state.leases.get_mut(lease_id) {
                lease.revoked.store(true, Ordering::SeqCst);
                lease.remaining.clear();
                found = true;
            }
            if !found {
                return Err(Refusal::LeaseNotFound);
            }
        }
        Entry {
            event: "revoke",
            action: LEASE_ACTION,
            reference: lease_id,
            caller: format!("by:{revoked_by}"),
            role: "revoker",
            thread_id: None,
        }
        .write(&self.audit, RemoteAuditOutcome::Ok, None)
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

    fn lease_key(&self, action: &str, subject: String) -> LeaseKey {
        LeaseKey {
            node_id: self.node_id.clone(),
            action: action.to_owned(),
            subject,
        }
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
            .filter(|key| approval_key_id(&key.public_key) == approval.approver_key_id)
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

    fn record_answer(&self, offer: &ActionOffer, approval: &ActionApproval) -> Result<(), Refusal> {
        let approved = approval.decision == HumanApprovalDecision::Approve;
        Entry {
            event: if approved { "approve" } else { "reject" },
            action: &offer.action,
            reference: &offer.offer_id,
            caller: format!("key:{}", approval.approver_key_id),
            role: approval.uv_method.as_str(),
            thread_id: Some(offer.requester.thread_id.as_str()),
        }
        .write(&self.audit, RemoteAuditOutcome::Ok, None)?;
        if approved {
            Ok(())
        } else {
            Err(Refusal::Rejected)
        }
    }

    fn record_offer_refusal(
        &self,
        offer: &ActionOffer,
        caller: &ApprovalRequester,
        refusal: Refusal,
    ) {
        // A rejection has its own record.
        if refusal == Refusal::Rejected {
            return;
        }
        let entry = Entry::asked("refuse", &offer.action, &offer.offer_id, caller);
        if *caller != offer.requester {
            return self.record_stranger(&entry, refusal);
        }
        let key = (offer.offer_id.clone(), offer.nonce);
        let mut state = self.state();
        let recorded = state.offers.get_mut(&key).map(|o| &mut o.refusals);
        let record = take_record(recorded);
        drop(state);
        if record {
            self.record_refusal(&entry, refusal);
        }
    }

    fn record_lease_refusal(&self, lease_id: &str, caller: &ApprovalRequester, refusal: Refusal) {
        let mut state = self.state();
        let Some(lease) = state.leases.get_mut(lease_id) else {
            drop(state);
            return self.record_stranger(
                &Entry::asked("refuse", LEASE_ACTION, "unknown", caller),
                refusal,
            );
        };
        let own = lease.requester == *caller;
        let record = own && take_record(Some(&mut lease.refusals));
        drop(state);
        let entry = Entry::asked("refuse", LEASE_ACTION, lease_id, caller);
        if !own {
            self.record_stranger(&entry, refusal);
        } else if record {
            self.record_refusal(&entry, refusal);
        }
    }

    /// A refusal of an offer this gate did not make. None of its text goes to the log.
    fn record_unknown(&self, refusal: Refusal) {
        let entry = Entry {
            event: "refuse",
            action: "unknown",
            reference: "unknown",
            caller: "unknown".into(),
            role: "unknown",
            thread_id: None,
        };
        self.record_stranger(&entry, refusal);
    }

    fn record_stranger(&self, entry: &Entry<'_>, refusal: Refusal) {
        let now = self.clock.monotonic_ms();
        {
            let mut state = self.state();
            let last = state.last_stranger_refusal;
            if last.is_some_and(|last| now - last < STRANGER_REFUSAL_INTERVAL_MS) {
                return;
            }
            state.last_stranger_refusal = Some(now);
        }
        self.record_refusal(entry, refusal);
    }

    fn record_refusal(&self, entry: &Entry<'_>, refusal: Refusal) {
        // The call is refused either way, and a failed write already left a warning.
        let _ = entry.write(
            &self.audit,
            RemoteAuditOutcome::Denied,
            Some(refusal.code()),
        );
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

/// A lease covers neither the highest risk nor a call that hands out a secret: its grants do not name the sink.
fn fits_a_lease(description: &ActionDescription) -> bool {
    description.risk_class != ApprovalRiskClass::R4 && description.sink_digest.is_none()
}

/// A key that signs without asking proves no person. It is enough for the lowest risk, when a person started the work
/// and the key is on another machine than the work.
fn check_unattended_key(offer: &ActionOffer, key: &ApproverKey) -> Result<(), Refusal> {
    if offer.risk_class != ApprovalRiskClass::R1 || offer.requester.origin.is_agent() {
        return Err(Refusal::UserPresenceRequired);
    }
    if key.device_id == offer.requester.machine || key.device_id == offer.target_node_id {
        return Err(Refusal::SelfApproval);
    }
    Ok(())
}

fn take_record(refusals: Option<&mut u8>) -> bool {
    match refusals {
        Some(refusals) if *refusals < MAX_RECORDED_REFUSALS => {
            *refusals += 1;
            true
        }
        _ => false,
    }
}

fn verified(public_key: &[u8; 32], message: &[u8], signature: &[u8]) -> bool {
    ring::signature::UnparsedPublicKey::new(&ring::signature::ED25519, public_key)
        .verify(message, signature)
        .is_ok()
}

/// The answer an agent gets for a refusal.
pub fn human_approval_error_to_surface(refusal: Refusal) -> SurfaceResult {
    let code = match refusal {
        Refusal::Format(_) => ErrorCode::InvalidRequest,
        Refusal::TooManyOpenOffers => ErrorCode::ResourceExhausted,
        Refusal::AuditUnavailable => ErrorCode::Internal,
        _ => ErrorCode::PermissionDenied,
    };
    SurfaceError::new(code, refusal.code(), refusal.to_string(), false)
        .with_details(json!({ "code": refusal.code() }))
        .into()
}

#[cfg(test)]
mod tests;
