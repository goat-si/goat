//! Host half of control.find, control.plan, control.run, control.status and control.undo. The router half and the
//! arguments are in goat2-host-ports mcp/control_plane.rs; what may change comes from the control registry
//! (goat2-contracts control_registry.rs).
//!
//! In full access a plan runs with the settings.write authorization of every machine it touches, except the changes of
//! [goat2_contracts::ALWAYS_ASK]. In any other mode so does a plan of routine steps (R0). Every other plan needs a
//! person's approval of exactly that plan, or a lease a person gave this run ([approval]). Whoever the call came from
//! counts as an agent.

mod approval;
mod card;
mod execute;
mod fleet;
mod person;
mod receipts;
mod request;
mod resolve;
mod review;
mod undo;

use std::collections::BTreeMap;

use goat2_contracts::{
    CONTROL_REGISTRY, ControlDescriptor, ControlDirectionSensitivity, ControlRiskClass,
    ControlWrite, HostSettings, MachineRef,
};
use goat2_host_ports::mcp::control_extended::{find_schema_spec, invalid_params};
use goat2_host_ports::mcp::control_plane::{
    ControlFindArgs, ControlPlanArgs, ControlRunArgs, ControlStatusArgs, ControlUndoArgs,
};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use self::execute::{Finished, new_receipt, run_steps};
use self::receipts::{Receipt, ReceiptStep, StepState};
use self::resolve::Resolved;
use self::review::{Look, review, shown_value, snapshots};
use crate::api::{Caller, ErrorCode, NextCall, SurfaceError, SurfaceResult};
use crate::control::remote_settings;
use crate::control::settings::settings_of;
use crate::core::Host;

const RUN: &str = "control.run";
const FIND_LIMIT: u32 = 25;
const STATUS_LIMIT: u32 = 10;

type Refused = Box<SurfaceResult>;

fn invalid(message: impl Into<String>) -> Refused {
    Box::new(invalid_params(message.into()))
}

fn decode<T: DeserializeOwned>(args: Value) -> Result<T, Refused> {
    serde_json::from_value(args).map_err(|error| invalid(error.to_string()))
}

pub(crate) async fn handle_host(
    host: &Host,
    caller: &Caller,
    path: &str,
    args: Value,
) -> Option<SurfaceResult> {
    let answer = match path {
        "control.find" => find(host, args).await,
        "control.plan" => plan(host, caller, args).await,
        RUN => Box::pin(run(host, caller, args)).await,
        "control.status" => status(host, caller, args).await,
        "control.undo" => undo(host, caller, args).await,
        _ => return None,
    };
    Some(answer.unwrap_or_else(|refused| *refused))
}

// ------------------------------------------------------------------ control.find

async fn find(host: &Host, args: Value) -> Result<SurfaceResult, Refused> {
    let args: ControlFindArgs = decode(args)?;
    let machine = remote_settings::resolve_target(host, args.host.as_deref()).map_err(Box::new)?;
    let query = args.query.unwrap_or_default().to_lowercase();
    let words: Vec<&str> = query.split_whitespace().collect();
    let wanted = |control: &&ControlDescriptor| {
        let text = format!("{} {}", control.id, description(control)).to_lowercase();
        args.scope.is_none_or(|scope| control.scope == scope)
            && (args.ids.as_ref()).is_none_or(|ids| ids.iter().any(|id| id == control.id))
            && words.iter().all(|word| text.contains(word))
    };
    let found: Vec<&ControlDescriptor> = CONTROL_REGISTRY.iter().filter(wanted).collect();
    let limit = args.limit.unwrap_or(FIND_LIMIT) as usize;
    let shown = &found[..found.len().min(limit)];
    let settings = if shown.iter().any(|control| control.is_setting()) {
        let settings = settings_of(host, machine.as_ref()).await;
        Some(settings.map_err(Box::new)?)
    } else {
        None
    };
    let mut controls: Vec<Value> = Vec::new();
    for control in shown {
        controls.push(entry(control, settings.as_ref()));
    }
    let mut out = json!({
        "controls": controls,
        "total": found.len(),
        "returned": shown.len(),
    });
    let unknown: Vec<&String> = (args.ids.iter().flatten())
        .filter(|id| goat2_contracts::control(id).is_none())
        .collect();
    if !unknown.is_empty() {
        out["unknownIds"] = json!(unknown);
    }
    if let Some(machine) = machine {
        out["machine"] = json!(machine);
    }
    crate::control::redact_host_value(host, &mut out);
    Ok(SurfaceResult::ok(out))
}

fn description(control: &ControlDescriptor) -> &'static str {
    let spec = find_schema_spec(control.id).map(|spec| spec.description);
    control.summary.or(spec).unwrap_or_default()
}

fn entry(control: &ControlDescriptor, settings: Option<&HostSettings>) -> Value {
    let mut out = json!({
        "id": control.id,
        "scope": control.scope,
        "access": control.access,
        "risk": control.risk,
        "description": description(control),
        "previewable": control.previewable,
        "verifiable": control.verifiable,
        "undoable": control.undoable,
        "inPlan": control.write != ControlWrite::Never,
    });
    match control.direction {
        ControlDirectionSensitivity::Fixed => {}
        ControlDirectionSensitivity::OnExpands(risk) => out["riskWhenOn"] = json!(risk),
        ControlDirectionSensitivity::OffExpands(risk) => out["riskWhenOff"] = json!(risk),
    }
    if control.always_asks() {
        out["alwaysAsks"] = json!(true);
    }
    if control.here_only {
        out["hereOnly"] = json!(true);
    }
    if let Some(args) = control.args {
        out["args"] = json!(args);
    }
    if let Some(spec) = find_schema_spec(control.id) {
        out["type"] = json!(spec.value_type);
        if let Some(allowed) = spec.allowed_values {
            out["allowedValues"] = json!(allowed);
        }
        if let Some(reason) = spec.reason {
            out["reason"] = json!(reason);
        }
    }
    if let Some(settings) = settings.filter(|_| control.is_setting()) {
        let value = shown_value(settings, control.id, None).unwrap_or(Value::Null);
        out["value"] = crate::control::settings::masked_setting(control.id, value);
    }
    out
}

// ------------------------------------------------------------------ control.plan and control.run

async fn plan(host: &Host, caller: &Caller, args: Value) -> Result<SurfaceResult, Refused> {
    let args: ControlPlanArgs = decode(args)?;
    let resolved = Resolved::new(host, Some(caller), &args.plan).await?;
    let look = Look::take(host, &resolved).await;
    let mut out = json!(review(host, &resolved, &look));
    if let Some(fleet) = &look.fleet {
        out["preflight"] = json!(fleet);
    }
    Ok(SurfaceResult::ok(out))
}

/// The run a request id stands for. As written: the router keys the call by the same text.
fn run_id(caller: &Caller, request: &str) -> String {
    let id = crate::util::stable_id(&[caller.thread_id.as_str(), RUN, request]);
    format!("ctl_{id}")
}

/// The receipt of a run that ended, for the same arguments. It is looked up before the plan is resolved: a run that
/// deleted a thread or an account left nothing its own names would still find.
async fn finished_run(
    host: &Host,
    run_id: &str,
    args: &ControlRunArgs,
) -> Result<Option<Receipt>, Refused> {
    let receipt = receipts::find(host, run_id).await?;
    let asked = args.plan.plan_hash_hex();
    Ok(receipt.filter(|receipt| {
        let expected = args.plan_hash.as_ref();
        receipt.is_settled()
            && receipt.asked_hash.as_ref() == Some(&asked)
            && expected.is_none_or(|hash| *hash == receipt.plan_hash)
    }))
}

/// Everything that comes before the key of a run is reserved: another plan than the hashed one is refused, a routine
/// plan needs the approval of every machine, and any other plan is decided and sent here, so an open question is never
/// kept as the answer of its key.
pub(crate) async fn precheck_run(
    host: &Host,
    caller: &Caller,
    args: &Value,
) -> Result<(), SurfaceResult> {
    let checked = async {
        let args: ControlRunArgs = decode(args.clone())?;
        let run_id = run_id(caller, &args.client_request_id);
        let asked = args.plan.plan_hash_hex();
        if approval::join(host, caller, &run_id, &asked).await? {
            return Ok(());
        }
        if approval::service(host).is_running(&run_id) {
            return Err(still_running());
        }
        if finished_run(host, &run_id, &args).await?.is_some() {
            return Ok(());
        }
        let resolved = Resolved::new(host, Some(caller), &args.plan).await?;
        resolved.check_hash(args.plan_hash.as_deref())?;
        resolved.check_caller(host, caller)?;
        if resolved.needs_human() {
            return approval::ensure(host, caller, &resolved, asked, &run_id).await;
        }
        if approval::already_ran(host, &resolved, &run_id).await? {
            return Ok(());
        }
        if resolved.plan.highest_risk() > ControlRiskClass::R0Routine
            && request::was_declined(host, caller, &resolved.plan.plan_hash_hex()).await?
        {
            return Err(approval::declined());
        }
        fleet::refuse_blocked(fleet::check(host, &resolved).await.as_ref())?;
        authorize(host, caller, &resolved).await
    };
    Box::pin(checked).await.map_err(|refused| *refused)
}

/// Checks settings.write for every machine of the plan, one after the other. The lock of the calling thread is let go
/// after each check, because the steps that follow wait for commands and for other machines.
async fn authorize(host: &Host, caller: &Caller, resolved: &Resolved) -> Result<(), Refused> {
    if resolved.asks_nobody() {
        return (crate::control::gate::check_live_write(host, caller, RUN).await)
            .map(drop)
            .map_err(Box::new);
    }
    for machine in resolved.targets() {
        resolved.check_mode(host, caller).await?;
        let target = machine.map(remote_settings::gate_target);
        crate::control::gate::fence_and_authorize_write(host, caller, RUN, target.as_deref())
            .await
            .map(drop)
            .map_err(Box::new)?;
    }
    resolved.check_mode(host, caller).await
}

fn still_running() -> Refused {
    Box::new(SurfaceResult::err(
        ErrorCode::Conflict,
        "still_running",
        "This run is still sending its steps. Look at it with control.status in a moment.",
        true,
    ))
}

fn approval_ended() -> Refused {
    Box::new(SurfaceResult::err(
        ErrorCode::Conflict,
        "approval_ended",
        "An approval ended before the plan started. Nothing ran. Call control.run again.",
        true,
    ))
}

async fn run(host: &Host, caller: &Caller, args: Value) -> Result<SurfaceResult, Refused> {
    let args: ControlRunArgs = decode(args)?;
    let run_id = run_id(caller, &args.client_request_id);
    if let Some(receipt) = finished_run(host, &run_id, &args).await? {
        return Ok(answer(host, &receipt, None, true));
    }
    let resolved = Resolved::new(host, Some(caller), &args.plan).await?;
    resolved.check_hash(args.plan_hash.as_deref())?;
    resolved.check_caller(host, caller)?;
    let running = (approval::service(host).claim(&run_id)).ok_or_else(still_running)?;
    if approval::already_ran(host, &resolved, &run_id).await? {
        let receipt = receipts::find(host, &run_id).await?;
        return receipt
            .map(|receipt| answer(host, &receipt, None, true))
            .ok_or_else(approval_ended);
    }
    if resolved.needs_human() {
        // Such a plan runs when the person approves it ([precheck_run]), and this one has no receipt.
        return Err(approval_ended());
    }
    match authorize(host, caller, &resolved).await {
        Ok(()) => {}
        // The card is open now. The next call finds the answer in the precheck.
        Err(refused) if refused.is_needs_human() => return Err(approval_ended()),
        Err(refused) => return Err(refused),
    }
    let mut receipt = new_receipt(host, &resolved, run_id, caller.thread_id.to_string());
    receipt.asked_hash = Some(args.plan.plan_hash_hex());
    let order = fleet::order(&resolved.plan, fleet::check(host, &resolved).await.as_ref());
    let (task_host, caller) = (host.clone(), caller.clone());
    // In a task of its own, so a call that is cut off leaves no plan half sent.
    let sent = tokio::spawn(async move {
        let stop = || {
            let task_host = task_host.clone();
            let caller = caller.clone();
            let resolved = resolved.clone();
            async move {
                if let Some(ended) = approval::run_ended(&task_host, &caller) {
                    return Some(ended);
                }
                resolved
                    .check_mode(&task_host, &caller)
                    .await
                    .is_err()
                    .then(approval::left_full_access)
            }
        };
        Box::pin(run_steps(
            &task_host, &running, &resolved, &order, receipt, stop,
        ))
        .await
    });
    let Finished {
        receipt,
        error,
        saved,
    } = sent.await.map_err(|_| request::unavailable())?;
    match error {
        Some(error) if !receipt.did_something() => Err(Box::new(error.into())),
        error => Ok(answer(host, &receipt, error.as_ref(), saved)),
    }
}

fn answer(
    host: &Host,
    receipt: &Receipt,
    error: Option<&SurfaceError>,
    saved: bool,
) -> SurfaceResult {
    let whole =
        |step: &ReceiptStep| matches!(step.state, StepState::Applied | StepState::Unchanged);
    let mut out = json!({
        "runId": receipt.run_id,
        "receiptId": receipt.run_id,
        "planHash": receipt.plan_hash,
        "state": if receipt.steps.iter().all(whole) { "applied" } else { "partial" },
        "steps": receipt.steps.iter().map(|step| step_json(step, None)).collect::<Vec<_>>(),
    });
    if let Some(lease_id) = &receipt.lease_id {
        out["leaseId"] = json!(lease_id);
    }
    if let Some(error) = error {
        out["message"] = json!(error.message);
    }
    if !saved {
        out["receiptSaved"] = json!(false);
    }
    crate::control::redact_host_value(host, &mut out);
    for (id, answer) in approval::service(host).take_answers(&receipt.run_id) {
        let steps = out["steps"].as_array_mut().into_iter().flatten();
        if let Some(step) = steps.into_iter().find(|step| step["id"] == json!(id)) {
            step["result"] = answer;
        }
    }
    SurfaceResult::ok(out)
}

fn receipts_unavailable() -> SurfaceError {
    SurfaceError::new(
        ErrorCode::Unavailable,
        "receipt_store_unavailable",
        "GOAT cannot read or write its record of control runs (control-runs.json), so nothing more ran.",
        false,
    )
}

// ------------------------------------------------------------------ control.status and control.undo

fn step_json(step: &ReceiptStep, holds: Option<bool>) -> Value {
    let mut out = json!({ "id": step.id, "control": step.control, "state": step.state });
    if let Some(machine) = &step.machine {
        out["machine"] = json!(machine);
    }
    if let Some(reason) = &step.reason {
        out["reason"] = json!(reason);
    }
    if let Some(holds) = holds {
        out["holds"] = json!(holds);
    }
    out
}

fn machines_of(receipts: &[Receipt]) -> Vec<Option<&MachineRef>> {
    let steps = receipts.iter().flat_map(|receipt| &receipt.steps);
    let machines: BTreeMap<Option<&str>, Option<&MachineRef>> = steps
        .map(|step| {
            let machine = step.machine.as_ref();
            (machine.map(|machine| machine.node_id.as_str()), machine)
        })
        .collect();
    machines.into_values().collect()
}

async fn status(host: &Host, caller: &Caller, args: Value) -> Result<SurfaceResult, Refused> {
    let args: ControlStatusArgs = decode(args)?;
    let limit = args.limit.unwrap_or(STATUS_LIMIT) as usize;
    let mut receipts = own_receipts(host, caller).await?;
    if let Some(run_id) = &args.run_id {
        receipts.retain(|receipt| receipt.run_id == *run_id);
        if receipts.is_empty() {
            return Err(run_not_found());
        }
    }
    receipts.truncate(limit);
    let machines = machines_of(&receipts);
    let now = snapshots(host, machines.clone()).await;
    let runs: Vec<Value> = (receipts.iter())
        .map(|receipt| {
            let steps = receipt.steps.iter();
            json!({
                "runId": receipt.run_id,
                "planHash": receipt.plan_hash,
                "startedAt": receipt.started_at,
                "steps": steps.map(|step| step_json(step, undo::holds(step, &now))).collect::<Vec<_>>(),
            })
        })
        .collect();
    let machines: Vec<Value> = (machines.into_iter())
        .map(|machine| {
            let id = machine.map(|machine| machine.node_id.clone());
            let mut states: BTreeMap<StepState, u32> = BTreeMap::new();
            for step in receipts.iter().flat_map(|receipt| &receipt.steps) {
                if step.machine.as_ref().map(|m| &m.node_id) == id.as_ref() {
                    *states.entry(step.state).or_default() += 1;
                }
            }
            let mut out = json!({ "local": id.is_none(), "steps": states });
            match now.get(&id) {
                Some(Err(reason)) => {
                    out["reachable"] = json!(false);
                    out["reason"] = json!(reason);
                }
                _ => out["reachable"] = json!(true),
            }
            if let Some(machine) = machine {
                out["machine"] = json!(machine);
            }
            out
        })
        .collect();
    let mut out = json!({ "runs": runs, "machines": machines });
    crate::control::redact_host_value(host, &mut out);
    Ok(SurfaceResult::ok(out))
}

fn run_not_found() -> Refused {
    Box::new(SurfaceResult::err(
        ErrorCode::NotFound,
        "not_found",
        "This thread has no control run with that id.",
        false,
    ))
}

/// The receipts of the calling thread, latest first.
async fn own_receipts(host: &Host, caller: &Caller) -> Result<Vec<Receipt>, Refused> {
    let mut receipts = receipts::all(host).await?;
    receipts.retain(|receipt| receipt.thread_id == caller.thread_id.as_str());
    Ok(receipts)
}

async fn undo(host: &Host, caller: &Caller, args: Value) -> Result<SurfaceResult, Refused> {
    let args: ControlUndoArgs = decode(args)?;
    let mut receipts = own_receipts(host, caller).await?;
    receipts.retain(|receipt| receipt.run_id == args.run_id);
    let receipt = receipts.first().ok_or_else(run_not_found)?;
    let now = snapshots(host, machines_of(&receipts)).await;
    let (plan, skipped) = undo::plan(receipt, |step| undo::for_agent(host, step, &now))?;
    let resolved = Resolved::new(host, Some(caller), &plan).await?;
    let look = Look::take(host, &resolved).await;
    let mut review = review(host, &resolved, &look);
    review.skipped = skipped;
    // control.run asks the person when a step of the reverse needs one.
    let next = NextCall {
        after: "now".to_owned(),
        path: RUN.to_owned(),
        args: None,
    };
    let mut out = json!(review);
    out["next"] = json!(next);
    Ok(SurfaceResult::ok(out))
}
