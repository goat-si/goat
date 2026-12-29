//! Scoped task lease issuance, acceptance, use, and revocation for [HumanApprovalGate].

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use goat2_contracts::human_approval::{
    ActionOffer, ApprovalDisplayField, ApprovalFormatError, ApprovalRequester, ApprovalRiskClass,
    LEASE_ACTION, LeaseKey, LeaseTerms, MAX_LEASE_GRANTS, ScopedTaskLease, canonical_args_hash,
};
use goat2_host_kit::remote_audit::RemoteAuditOutcome;
use goat2_host_kit::util::new_id;
use goat2_host_ports::human_approval::{
    ActionDescription, ActionRequest, ApproverKey, HumanApprovalError as Refusal,
};
use serde_json::Value;

use super::audit::Entry;
use super::{Approved, Deadline, ExecutionPermit, HumanApprovalGate};

/// Longest a lease can last.
pub const MAX_LEASE_TTL_MS: i64 = 60 * 60 * 1000;

#[derive(Clone)]
pub(super) struct PendingLease {
    pub(super) lease_id: String,
    pub(super) ends: Deadline,
    /// The risk each grant had when the person was asked.
    pub(super) risks: BTreeMap<LeaseKey, ApprovalRiskClass>,
    pub(super) revoked: Arc<AtomicBool>,
}

pub(super) struct ActiveLease {
    pub(super) offer: ActionOffer,
    pub(super) terms: LeaseTerms,
    pub(super) approver: ApproverKey,
    pub(super) remaining: BTreeMap<LeaseKey, u8>,
    pub(super) risks: BTreeMap<LeaseKey, ApprovalRiskClass>,
    pub(super) ends: Deadline,
    pub(super) revoked: Arc<AtomicBool>,
    pub(super) refusals: u8,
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

/// A lease that can still be used.
#[derive(Debug, Clone)]
pub struct LeaseStanding {
    /// What the person read and approved.
    pub offer: ActionOffer,
    pub terms: LeaseTerms,
    /// Uses left, without the grants that have none.
    pub remaining: BTreeMap<LeaseKey, u8>,
}

impl HumanApprovalGate {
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
                offer: offer.clone(),
                approver,
                remaining: terms.grants.clone(),
                terms,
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
            if lease.offer.requester != request.requester {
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

    /// The leases that can still be used, soonest end first.
    pub fn leases(&self) -> Vec<LeaseStanding> {
        let mut state = self.state();
        let now = state.now(&*self.clock);
        let mut standing: Vec<LeaseStanding> = (state.leases.values())
            .filter(|lease| !lease.ends.passed(now) && !lease.revoked.load(Ordering::SeqCst))
            .map(|lease| {
                let mut remaining = lease.remaining.clone();
                remaining.retain(|_, uses| *uses > 0);
                LeaseStanding {
                    offer: lease.offer.clone(),
                    terms: lease.terms.clone(),
                    remaining,
                }
            })
            .filter(|lease| !lease.remaining.is_empty())
            .collect();
        standing.sort_by_key(|lease| lease.terms.expires_at_ms);
        standing
    }

    /// Ends a lease now, also one the person has not answered yet. No permit of it starts afterwards, and work that is
    /// running sees [super::StartedExecution::is_revoked]. An audit error does not undo the revocation.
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

    fn lease_key(&self, action: &str, subject: String) -> LeaseKey {
        LeaseKey {
            node_id: self.node_id.clone(),
            action: action.to_owned(),
            subject,
        }
    }
}

/// A lease covers no destructive or trust action, and no call that hands out a secret: its grants do not name the sink.
fn fits_a_lease(description: &ActionDescription) -> bool {
    description.risk_class <= ApprovalRiskClass::R2 && description.sink_digest.is_none()
}
