//! What the gate writes to the owner's remote-calls.jsonl, and how many refusals it records there.

use goat2_contracts::human_approval::{ActionOffer, ApprovalRequester, LEASE_ACTION};
use goat2_host_kit::remote_audit::{
    RemoteAuditInput, RemoteAuditLogger, RemoteAuditOutcome, RemoteAuditSurface,
};

use super::{
    Approved, HumanApprovalGate, MAX_RECORDED_REFUSALS, Refusal, STRANGER_REFUSAL_INTERVAL_MS,
};

/// One line of the audit log. It has no place for arguments, displayed text or the agent's reason.
pub(super) struct Entry<'a> {
    pub(super) event: &'static str,
    pub(super) action: &'a str,
    /// Offer id or lease id.
    pub(super) reference: &'a str,
    /// `node:`, `key:` or `by:` and an id. The log refuses ids that look like a token, which a bare node id can.
    pub(super) caller: String,
    pub(super) role: &'a str,
    pub(super) thread_id: Option<&'a str>,
}

impl<'a> Entry<'a> {
    pub(super) fn asked(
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

    pub(super) fn of(event: &'static str, approved: &'a Approved) -> Self {
        Self::asked(
            event,
            &approved.request.action,
            &approved.reference,
            &approved.request.requester,
        )
    }

    pub(super) fn write(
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
    pub(super) fn record_offer_refusal(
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

    pub(super) fn record_lease_refusal(
        &self,
        lease_id: &str,
        caller: &ApprovalRequester,
        refusal: Refusal,
    ) {
        let mut state = self.state();
        let Some(lease) = state.leases.get_mut(lease_id) else {
            drop(state);
            return self.record_stranger(
                &Entry::asked("refuse", LEASE_ACTION, "unknown", caller),
                refusal,
            );
        };
        let own = lease.offer.requester == *caller;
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
    pub(super) fn record_unknown(&self, refusal: Refusal) {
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
