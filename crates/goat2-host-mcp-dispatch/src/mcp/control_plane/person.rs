//! What the person sees and does about control runs in Settings > Agent approvals: leases to revoke, and receipts with an
//! Undo. The click there is the person's approval, so an undo passes the same gate as an approved plan and never asks a
//! second time.

use std::collections::HashSet;

use async_trait::async_trait;
use goat2_contracts::human_approval::{
    ApprovalDisplayField, ApprovalRequester, RequestOrigin as AskedBy,
};
use goat2_contracts::{
    ControlApprovalsSnapshot, ControlLeaseView, ControlReceiptStatus, ControlReceiptView,
    ControlUndoState, RunId, ThreadId,
};
use goat2_host_mcp::human_approval_lease::human_approval_error_to_surface;
use goat2_host_ports::agent_approvals::AgentApprovals;
use goat2_host_ports::human_approval::{ActionDescription, ActionRequest};
use serde_json::json;

use super::approval::{Approvals, service};
use super::card;
use super::execute::{new_receipt, run_steps};
use super::receipts::{self, Receipt, ReceiptStep, StepState};
use super::request::unavailable;
use super::resolve::{Resolved, this_machine};
use super::review::{Look, review, snapshots};
use super::{Refused, machines_of, receipts_unavailable, run_not_found, still_running, undo};
use crate::api::{ErrorCode, SurfaceError, SurfaceResult};
use crate::core::Host;
use crate::surface::McpSurface;

/// Receipts one answer lists.
const RECEIPTS_SHOWN: usize = 50;
const UNDO: &str = "control.undo";

#[async_trait]
impl AgentApprovals for McpSurface {
    async fn control_approvals(&self) -> Result<ControlApprovalsSnapshot, SurfaceError> {
        snapshot(self).await.map_err(to_error)
    }

    async fn revoke_control_lease(&self, lease_id: String) -> Result<(), SurfaceError> {
        let approvals = service(self);
        tokio::task::spawn_blocking(move || approvals.gate.revoke_lease(&lease_id, "person"))
            .await
            .map_err(|_| to_error(unavailable()))?
            .map_err(|error| to_error(Box::new(human_approval_error_to_surface(error))))
    }

    async fn undo_control_run(&self, receipt_id: String) -> Result<(), SurfaceError> {
        Box::pin(take_back(self, &receipt_id))
            .await
            .map_err(to_error)
    }
}

fn to_error(refused: Refused) -> SurfaceError {
    match *refused {
        SurfaceResult::Error { error } => error,
        _ => receipts_unavailable(),
    }
}

async fn snapshot(host: &Host) -> Result<ControlApprovalsSnapshot, Refused> {
    let approvals = service(host);
    let standing = {
        let approvals = approvals.clone();
        tokio::task::spawn_blocking(move || approvals.gate.leases())
            .await
            .map_err(|_| unavailable())?
    };
    // A lease belongs to one run. Once that ended nothing can use it, whatever time it has left.
    let live = |thread: &ThreadId, run: &RunId| {
        host.runtime_of(thread)
            .is_some_and(|now| now.active_run.as_ref() == Some(run))
    };
    let here = card::label(&this_machine(host));
    let leases = (standing.into_iter())
        .filter(|lease| live(&lease.terms.thread_id, &lease.terms.run_id))
        .map(|lease| {
            let mut target_nodes: Vec<String> = Vec::new();
            for key in lease.terms.grants.keys() {
                let machine = key.subject.split(": ").next().unwrap_or_default();
                let machine = if machine == card::HERE {
                    &here
                } else {
                    machine
                };
                if !target_nodes.iter().any(|known| known == machine) {
                    target_nodes.push(machine.to_owned());
                }
            }
            let one = target_nodes.len() == 1;
            ControlLeaseView {
                lease_id: lease.terms.lease_id,
                plan_hash: hex(&lease.terms.plan_hash),
                thread_id: lease.terms.thread_id,
                target_nodes,
                risk_class: lease.offer.risk_class,
                expires_at_ms: lease.terms.expires_at_ms,
                signed_display_fields: (lease.remaining.iter())
                    .map(|(key, uses)| {
                        // The row already names its only machine.
                        let what = key.subject.split_once(": ").filter(|_| one);
                        let what = what.map_or(&*key.subject, |(_, what)| what);
                        ApprovalDisplayField {
                            label: key.action.clone(),
                            value: format!("{what} ({uses} left)"),
                        }
                    })
                    .collect(),
            }
        })
        .collect();
    let receipts = receipts::all(host).await?;
    let undone = undone(&receipts);
    let receipts = (receipts.iter())
        // A run that is still being sent has no outcome yet.
        .filter(|receipt| receipt.is_settled() && !approvals.is_running(&receipt.run_id))
        .take(RECEIPTS_SHOWN)
        .map(|receipt| receipt_view(host, &approvals, receipt, undone.contains(&receipt.run_id)))
        .collect();
    Ok(ControlApprovalsSnapshot {
        server_now_ms: chrono::Utc::now().timestamp_millis(),
        leases,
        receipts,
    })
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The runs a later one took back.
fn undone(receipts: &[Receipt]) -> HashSet<String> {
    (receipts.iter())
        .filter(|receipt| receipt.did_something())
        .filter_map(|receipt| receipt.undo_of.clone())
        .collect()
}

fn receipt_view(
    host: &Host,
    approvals: &Approvals,
    receipt: &Receipt,
    undone: bool,
) -> ControlReceiptView {
    let here = host.settings_store().get();
    let reversible = |step: &ReceiptStep| {
        // A linked machine is read when the person clicks.
        let settings = step.machine.is_none().then_some(&here);
        let kept = approvals.kept(&receipt.run_id, &step.id);
        undo::for_person(host, step, kept.as_ref(), settings).is_ok()
    };
    let undo = if undone {
        Some(ControlUndoState::Undone)
    } else if receipt.steps.iter().any(reversible) {
        Some(ControlUndoState::Available)
    } else {
        None
    };
    let mut target_nodes: Vec<String> = Vec::new();
    for step in &receipt.steps {
        let name = machine_name(host, step);
        if !target_nodes.contains(&name) {
            target_nodes.push(name);
        }
    }
    let several = target_nodes.len() > 1;
    let decided = chrono::DateTime::parse_from_rfc3339(&receipt.started_at);
    ControlReceiptView {
        receipt_id: receipt.run_id.clone(),
        thread_id: ThreadId::new(receipt.thread_id.as_str()),
        target_nodes,
        decided_at_ms: decided.map_or(0, |at| at.timestamp_millis()),
        status: status(receipt),
        signed_display_fields: (receipt.steps.iter())
            .map(|step| field(host, step, several))
            .collect(),
        undo,
    }
}

fn machine_name(host: &Host, step: &ReceiptStep) -> String {
    match &step.machine {
        Some(machine) => card::label(machine),
        None => card::label(&this_machine(host)),
    }
}

/// What one step did. Its machine is named only in a run on several.
fn field(host: &Host, step: &ReceiptStep, several: bool) -> ApprovalDisplayField {
    let mut change = [step.before.clone(), Some(step.after.clone())];
    for value in change.iter_mut().flatten() {
        crate::control::redact_host_value(host, value);
    }
    let change: Vec<String> = change.iter().flatten().map(card::value_text).collect();
    let change = change.join(" \u{2192} ");
    let state = match step.state {
        StepState::Applied => "applied",
        StepState::Unchanged => "already so",
        StepState::Failed => "failed",
        StepState::NotRun => "not run",
        StepState::Unknown => "outcome unknown",
    };
    ApprovalDisplayField {
        label: step.control.clone(),
        value: if several {
            format!("{}: {change} ({state})", machine_name(host, step))
        } else {
            format!("{change} ({state})")
        },
    }
}

fn status(receipt: &Receipt) -> ControlReceiptStatus {
    let any = |state| receipt.steps.iter().any(|step| step.state == state);
    let missing = any(StepState::Failed) || any(StepState::NotRun);
    if any(StepState::Unknown) {
        ControlReceiptStatus::UnknownOutcome
    } else if !missing {
        ControlReceiptStatus::Accepted
    } else if any(StepState::Applied) {
        ControlReceiptStatus::Partial
    } else {
        ControlReceiptStatus::Rejected
    }
}

/// The person's Undo of one run.
async fn take_back(host: &Host, run_id: &str) -> Result<(), Refused> {
    let approvals = service(host);
    let _one = approvals.undo.lock().await;
    if approvals.is_running(run_id) {
        return Err(still_running());
    }
    let all = receipts::all(host).await?;
    let receipt =
        (all.iter().find(|receipt| receipt.run_id == run_id)).ok_or_else(run_not_found)?;
    if undone(&all).contains(run_id) {
        return Err(Box::new(SurfaceResult::err(
            ErrorCode::Conflict,
            "already_undone",
            "This run was already taken back.",
            false,
        )));
    }
    let now = snapshots(host, machines_of(std::slice::from_ref(receipt))).await;
    let (plan, skipped) = undo::plan(receipt, |step| {
        let machine = step.machine.as_ref().map(|machine| machine.node_id.clone());
        let settings = now.get(&machine).and_then(|read| read.as_ref().ok());
        let kept = approvals.kept(run_id, &step.id);
        undo::for_person(
            host,
            step,
            kept.as_ref(),
            Some(settings.ok_or("not_checked")?),
        )
    })?;
    let resolved = Resolved::new(host, None, &plan).await?;
    let look = Look::take(host, &resolved).await;
    look.refuse_blocked()?;
    let shown = review(host, &resolved, &look);
    let undo_id = crate::util::new_id("ctl_undo");
    let request = ActionRequest {
        requester: ApprovalRequester {
            machine: this_machine(host).node_id,
            thread_id: ThreadId::new(receipt.thread_id.as_str()),
            run_id: RunId::new(run_id),
            origin: AskedBy::PersonStarted,
        },
        action: UNDO.to_owned(),
        args: json!({ "planHash": shown.plan_hash, "runId": undo_id }),
    };
    let description = ActionDescription {
        risk_class: resolved.approval_class(),
        subject: shown.plan_hash.clone(),
        display_fields: card::fields(&resolved, &shown)?,
        sink_digest: None,
        state_revision: look.revision(host, &resolved),
    };
    let (started, offer_id) = approvals.start_clicked(request, description).await?;
    let mut undo = new_receipt(host, &resolved, undo_id, receipt.thread_id.clone());
    undo.approval_id = Some(offer_id);
    undo.undo_of = Some(run_id.to_owned());
    let running = approvals.claim(&undo.run_id).ok_or_else(still_running)?;
    let finished = run_steps(host, &running, &resolved, &look.order, undo, || async {
        None
    })
    .await;
    let ok = finished.error.is_none();
    approvals.finish(vec![started], ok).await;
    match finished.error {
        Some(error) => Err(Box::new(error.into())),
        // What could not be taken back is not hidden behind a success.
        None if skipped.iter().any(|step| step.reason != "not_applied") => {
            let error = SurfaceError::new(
                ErrorCode::FailedPrecondition,
                "partially_undone",
                "Some changes were taken back. The others changed again since, or cannot be undone.",
                false,
            );
            let error = error.with_details(json!({ "skipped": skipped }));
            Err(Box::new(error.into()))
        }
        None => Ok(()),
    }
}
