//! Checks a person's signed approval on the machine that will act (human_approval/1).
//!
//! [HumanApprovalGate] signs offers for its own machine, checks the answers, and hands out an [ExecutionPermit] for one
//! call. A caller names the action and its arguments and nothing else: risk, displayed text, secret sink and state
//! revision come from this machine's [ApprovalPolicy], and the permit carries the arguments that were approved.
//!
//! Open offers and leases live in memory. The gate makes a new boot id when it starts, so a restart ends all of them.
//! Every step goes to the owner's remote-calls.jsonl, and nothing runs when that write fails.
//!
//! The methods write to disk and call into the host, so async code runs them on a blocking thread.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use goat2_contracts::human_approval::{
    ActionApproval, ActionOffer, ApprovalDisplayField, ApprovalFormatError, ApprovalRequester,
    ApprovalRiskClass, HumanApprovalDecision, LEASE_ACTION, LeaseKey, LeaseTerms,
    MAX_APPROVAL_ACTION_CHARS, ScopedTaskLease, approval_key_id, canonical_args_hash,
    check_identifier,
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
/// One thread cannot take every place.
const MAX_OPEN_OFFERS_PER_THREAD: usize = 16;
/// Refusals recorded for one offer or lease, so repeated bad answers cannot push older records out of the log.
const MAX_RECORDED_REFUSALS: u8 = 8;
/// Refusals that name no offer or lease of this gate share one record per minute.
const UNKNOWN_REFUSAL_INTERVAL_MS: i64 = 60 * 1000;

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
    last_unknown_refusal: Option<i64>,
}

struct IssuedOffer {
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
    revoked: Arc<AtomicBool>,
}

struct ActiveLease {
    requester: ApprovalRequester,
    approver: ApproverKey,
    remaining: BTreeMap<LeaseKey, u8>,
    ends: Deadline,
    revoked: Arc<AtomicBool>,
    refusals: u8,
}

/// Over as soon as either clock says so: the wall clock keeps running while the machine sleeps, and the monotonic one
/// cannot be set back.
#[derive(Clone, Copy)]
struct Deadline {
    wall: i64,
    monotonic: i64,
}

impl Deadline {
    fn after(clock: &dyn ApprovalClock, ttl_ms: i64) -> Self {
        Self {
            wall: clock.now_ms().saturating_add(ttl_ms),
            monotonic: clock.monotonic_ms().saturating_add(ttl_ms),
        }
    }

    fn passed(self, clock: &dyn ApprovalClock) -> bool {
        clock.now_ms() >= self.wall || clock.monotonic_ms() >= self.monotonic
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

/// A call that may run now. Run it with [StartedExecution::args] and end it with [StartedExecution::finish].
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
    caller: &'a str,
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
            caller: &by.machine,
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
            caller_node_id: self.caller.to_owned(),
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
        let description = self.describe(&request.action, &request.args)?;
        let args_hash = canonical_args_hash(&request.action, &request.args)?;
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
        let mut risk_class = ApprovalRiskClass::R2;
        let mut grants = BTreeMap::new();
        for grant in &request.grants {
            let described = self.describe(&grant.action, &grant.args)?;
            if described.risk_class == ApprovalRiskClass::R4 {
                return Err(Refusal::LeaseNotAllowed);
            }
            risk_class = risk_class.max(described.risk_class);
            let key = self.lease_key(&grant.action, described.subject);
            if grants.insert(key, grant.uses).is_some() {
                return Err(Refusal::Format(ApprovalFormatError("grants")));
            }
        }
        let ends = Deadline::after(&*self.clock, request.ttl_ms);
        let terms = LeaseTerms {
            lease_id: new_id("lease"),
            plan_hash: request.plan_hash,
            thread_id: request.requester.thread_id.clone(),
            run_id: request.requester.run_id.clone(),
            grants,
            expires_at_ms: ends.wall,
        };
        terms.validate()?;
        let mut display_fields = vec![ApprovalDisplayField {
            label: "Time limit".into(),
            value: format!("{} seconds", (request.ttl_ms + 999) / 1000),
        }];
        display_fields.extend(terms.grants.iter().map(|(key, uses)| ApprovalDisplayField {
            label: key.action.clone(),
            value: format!("{} (uses: {uses})", key.subject),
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
        let ends = Deadline::after(&*self.clock, OFFER_TTL_MS);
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
            expires_at_ms: ends.wall,
            signature: Vec::new(),
        };
        offer.validate()?;
        offer.signature = self.signer.sign(&offer.signing_bytes()).to_vec();
        let key = (offer.offer_id.clone(), offer.nonce);
        let thread_id = requester.thread_id.as_str().to_owned();
        {
            let mut state = self.state();
            state.prune(&*self.clock);
            let of_thread = state.offers.values().filter(|o| o.thread_id == thread_id);
            if of_thread.count() >= MAX_OPEN_OFFERS_PER_THREAD
                || state.offers.len() >= MAX_OPEN_OFFERS
            {
                return Err(Refusal::TooManyOpenOffers);
            }
            state.offers.insert(
                key.clone(),
                IssuedOffer {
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
        self.approve_call(offer, approval, request)
            .inspect_err(|refusal| self.record_offer_refusal(offer, *refusal))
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
            .inspect_err(|refusal| self.record_offer_refusal(offer, *refusal))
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
        if pending.ends.passed(&*self.clock) {
            return Err(Refusal::LeaseExpired);
        }
        state.leases.insert(
            pending.lease_id,
            ActiveLease {
                requester: offer.requester.clone(),
                approver,
                remaining: terms.grants,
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
        self.take_use(lease_id, request)
            .inspect_err(|refusal| self.record_lease_refusal(lease_id, *refusal))
    }

    fn take_use(&self, lease_id: &str, request: ActionRequest) -> Result<ExecutionPermit, Refusal> {
        // Also refuses arguments that are too large to have been approved.
        canonical_args_hash(&request.action, &request.args)?;
        let description = self.describe(&request.action, &request.args)?;
        if description.risk_class == ApprovalRiskClass::R4 {
            return Err(Refusal::LeaseNotAllowed);
        }
        let key = self.lease_key(&request.action, description.subject.clone());
        let approved = {
            let mut state = self.state();
            let lease = state
                .leases
                .get_mut(lease_id)
                .ok_or(Refusal::LeaseNotFound)?;
            if lease.revoked.load(Ordering::SeqCst) {
                return Err(Refusal::LeaseRevoked);
            }
            if lease.ends.passed(&*self.clock) {
                return Err(Refusal::LeaseExpired);
            }
            if lease.requester != request.requester {
                return Err(Refusal::RequestMismatch);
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
            caller: revoked_by,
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
        let _state = self.state();
        if approved.revoked.load(Ordering::SeqCst) {
            return Err(Refusal::LeaseRevoked);
        }
        if approved.ends.passed(&*self.clock) {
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
        // Only an expired offer leaves the table, and this gate signed the one at hand.
        let issued = state
            .offers
            .get_mut(&(offer.offer_id.clone(), offer.nonce))
            .ok_or(Refusal::OfferExpired)?;
        if issued.answered {
            return Err(Refusal::OfferReplayed);
        }
        if issued.ends.passed(&*self.clock) {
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
            caller: &approval.approver_key_id,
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

    fn record_offer_refusal(&self, offer: &ActionOffer, refusal: Refusal) {
        let mut state = self.state();
        let issued = state.offers.get_mut(&(offer.offer_id.clone(), offer.nonce));
        let recorded = issued.map(|o| &mut o.refusals);
        // A rejection has its own record.
        if refusal == Refusal::Rejected || !take_record(recorded) {
            return;
        }
        drop(state);
        self.record_refusal(
            &Entry::asked("refuse", &offer.action, &offer.offer_id, &offer.requester),
            refusal,
        );
    }

    fn record_lease_refusal(&self, lease_id: &str, refusal: Refusal) {
        let mut state = self.state();
        let Some(lease) = state.leases.get_mut(lease_id) else {
            drop(state);
            return self.record_unknown(refusal);
        };
        if !take_record(Some(&mut lease.refusals)) {
            return;
        }
        let requester = lease.requester.clone();
        drop(state);
        self.record_refusal(
            &Entry::asked("refuse", LEASE_ACTION, lease_id, &requester),
            refusal,
        );
    }

    /// A refusal of something this gate did not make. None of its text goes to the log.
    fn record_unknown(&self, refusal: Refusal) {
        let now = self.clock.monotonic_ms();
        {
            let mut state = self.state();
            let last = state.last_unknown_refusal;
            if last.is_some_and(|last| now - last < UNKNOWN_REFUSAL_INTERVAL_MS) {
                return;
            }
            state.last_unknown_refusal = Some(now);
        }
        self.record_refusal(
            &Entry {
                event: "refuse",
                action: "unknown",
                reference: "unknown",
                caller: "unknown",
                role: "unknown",
                thread_id: None,
            },
            refusal,
        );
    }

    fn record_refusal(&self, entry: &Entry<'_>, refusal: Refusal) {
        // The call is refused either way, and a failed write already left a warning.
        let _ = entry.write(
            &self.audit,
            RemoteAuditOutcome::Denied,
            Some(refusal.code()),
        );
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl State {
    fn prune(&mut self, clock: &dyn ApprovalClock) {
        self.offers.retain(|_, offer| !offer.ends.passed(clock));
        // Work that outlives its lease can still be revoked.
        self.leases
            .retain(|_, lease| !lease.ends.passed(clock) || Arc::strong_count(&lease.revoked) > 1);
    }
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
