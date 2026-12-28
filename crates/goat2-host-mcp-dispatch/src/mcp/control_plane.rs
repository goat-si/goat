//! Host half of control.find, control.plan, control.run, control.status and control.undo. The router half and the
//! arguments are in goat2-host-ports mcp/control_plane.rs; what may change comes from the control registry
//! (goat2-contracts control_registry.rs).
//!
//! control.run changes something only when every step of its plan is routine (R0). Any other plan is answered with
//! needs_human before a key is reserved, and none of its steps run. Whoever the call came from counts as an agent.
//! A routine plan still needs the settings.write authorization of every machine it touches.

mod receipts;

use std::collections::BTreeMap;

use futures_util::future::join_all;
use goat2_contracts::{
    ActionPlan, ActionRisk, ActionStep, CONTROL_REGISTRY, ClientFrame, ControlAccess,
    ControlAction, ControlDescriptor, ControlDiff, ControlDirectionSensitivity, ControlPlanReview,
    ControlRiskClass, ControlSkippedStep, ControlStepReview, ControlWrite, HostSettings,
    MachineRef, PLANNABLE_ACTIONS, PlanError, SettingUpdate,
};
use goat2_host_ports::mcp::control_extended::{find_schema_spec, invalid_params};
use goat2_host_ports::mcp::control_plane::{
    ControlFindArgs, ControlPlanArgs, ControlRunArgs, ControlStatusArgs, ControlUndoArgs,
};
use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};
use tokio::sync::OwnedMutexGuard;

use self::receipts::{Receipt, ReceiptStep, StepState};
use crate::api::{
    Caller, ErrorCode, Handoff, HandoffApproval, NextCall, SurfaceError, SurfaceResult, WsHost,
};
use crate::control::remote_settings;
use crate::control::settings as rules;
use crate::core::Host;

const RUN: &str = "control.run";
const FIND_LIMIT: u32 = 25;
const STATUS_LIMIT: u32 = 10;

type Refused = Box<SurfaceResult>;

fn decode<T: DeserializeOwned>(args: Value) -> Result<T, Refused> {
    serde_json::from_value(args).map_err(|error| Box::new(invalid_params(error.to_string())))
}

pub(crate) async fn handle_host(
    host: &Host,
    caller: &Caller,
    path: &str,
    args: Value,
) -> Option<SurfaceResult> {
    let answer = match path {
        "control.find" => find(host, args).await,
        "control.plan" => plan(host, args).await,
        RUN => run(host, caller, args).await,
        "control.status" => status(host, caller, args).await,
        "control.undo" => undo(host, caller, args).await,
        _ => return None,
    };
    Some(answer.unwrap_or_else(|refused| *refused))
}

// ------------------------------------------------------------------ plans on real machines

/// A plan whose hosts are machine ids, with those machines and the class of every step.
struct Resolved {
    plan: ActionPlan,
    machines: BTreeMap<String, MachineRef>,
    risks: Vec<ActionRisk>,
}

struct PlanRefused(Refused);

impl From<PlanError> for PlanRefused {
    fn from(error: PlanError) -> Self {
        Self(Box::new(invalid_params(error.to_string())))
    }
}

impl Resolved {
    fn new(host: &Host, plan: &ActionPlan) -> Result<Self, Refused> {
        let mut machines = BTreeMap::new();
        let plan = plan
            .with_hosts(|name| {
                let machine = remote_settings::resolve_target(host, name)
                    .map_err(|refused| PlanRefused(Box::new(refused)))?;
                Ok::<_, PlanRefused>(machine.map(|machine| {
                    let id = machine.node_id.clone();
                    machines.insert(id.clone(), machine);
                    id
                }))
            })
            .map_err(|refused| refused.0)?;
        let mut risks = Vec::with_capacity(plan.steps().len());
        for step in plan.steps() {
            risks.push(step.action.classify().map_err(|e| PlanRefused::from(e).0)?);
            check_value(&step.action)?;
        }
        Ok(Self {
            plan,
            machines,
            risks,
        })
    }

    fn needs_human(&self) -> bool {
        (self.risks.iter()).any(|class| class.risk > ControlRiskClass::R0Routine)
    }

    fn machine(&self, step: &ActionStep) -> Option<&MachineRef> {
        self.machines.get(step.host.as_deref()?)
    }

    /// This machine (None) and the linked ones the plan touches, each once.
    fn targets(&self) -> Vec<Option<&MachineRef>> {
        let here = self.plan.steps().iter().any(|step| step.host.is_none());
        let here = here.then_some(None);
        here.into_iter()
            .chain(self.machines.values().map(Some))
            .collect()
    }

    fn check_hash(&self, expected: Option<&str>) -> Result<(), Refused> {
        let hash = self.plan.plan_hash_hex();
        if expected.is_none_or(|expected| expected == hash) {
            return Ok(());
        }
        Err(Box::new(SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_request",
            "planHash belongs to another plan. Nothing ran. Pass the plan control.plan returned.",
            false,
        )))
    }
}

/// The same value rules as environment.settings_update for a setting agents write, and the person's for the rest.
fn check_value(action: &ControlAction) -> Result<(), Refused> {
    let ControlAction::UpdateSetting(update) = action else {
        return Ok(());
    };
    let (key, value) = (update.key(), update.value());
    let checked = if rules::is_agent_writable(key) {
        rules::validate_value_for_key(key, value)
    } else {
        rules::validate_human_value_for_key(key, value)
    };
    checked.map_err(|error| Box::new((*error).into()))
}

/// The settings of this machine (None) or a linked one.
async fn settings_of(
    host: &Host,
    machine: Option<&MachineRef>,
) -> Result<HostSettings, SurfaceResult> {
    match machine {
        None => Ok(host.settings_store().get()),
        Some(machine) => Box::pin(remote_settings::fetch_remote_settings(host, machine))
            .await
            .map(|(settings, _)| settings),
    }
}

type Snapshots = BTreeMap<Option<String>, Result<HostSettings, String>>;

async fn snapshots(host: &Host, targets: Vec<Option<&MachineRef>>) -> Snapshots {
    let reads = targets.into_iter().map(|machine| async move {
        let id = machine.map(|machine| machine.node_id.clone());
        let settings = settings_of(host, machine).await.map_err(|refused| {
            let reason = refused.error().map(|error| error.reason.clone());
            reason.unwrap_or_else(|| "unavailable".to_owned())
        });
        (id, settings)
    });
    join_all(reads).await.into_iter().collect()
}

/// What an agent may see of a setting: None when the value belongs to the person. The two cleanup settings are changed
/// field by field, so theirs holds only the fields the patch names.
fn shown_value(settings: &HostSettings, key: &str, patch: Option<&Value>) -> Option<Value> {
    if !rules::is_agent_writable(key) {
        return None;
    }
    let value = rules::agent_setting_value(settings, key).unwrap_or(Value::Null);
    Some(match (key, patch) {
        ("storageCleanup", Some(patch)) => named_fields(&value, patch),
        ("worktreeCleanup", Some(patch))
            if patch["rules"].is_object() && value["rules"].is_object() =>
        {
            json!({ "mode": value["mode"], "rules": named_fields(&value["rules"], &patch["rules"]) })
        }
        _ => value,
    })
}

/// The fields of now that patch names. Now has to hold every field a patch can name: a missing one would read as null,
/// which turns a cleanup rule off.
fn named_fields(now: &Value, patch: &Value) -> Value {
    let names = patch.as_object().into_iter().flat_map(Map::keys);
    Value::Object(
        names
            .map(|name| (name.clone(), now[name].clone()))
            .collect(),
    )
}

async fn review(host: &Host, resolved: &Resolved) -> ControlPlanReview {
    let now = snapshots(host, resolved.targets()).await;
    let steps = resolved.plan.steps().iter().zip(&resolved.risks);
    let steps = steps.map(|(step, class)| {
        let settings = now.get(&step.host);
        let mut after = step.action.after();
        let mut before = match (&step.action, settings) {
            (ControlAction::UpdateSetting(update), Some(Ok(settings))) => {
                shown_value(settings, update.key(), Some(&after))
            }
            _ => None,
        };
        let changes = before.as_ref().map(|before| *before != after);
        crate::control::redact_host_value(host, &mut after);
        if let Some(before) = &mut before {
            crate::control::redact_host_value(host, before);
        }
        let belongs_to_person = class.control.access == ControlAccess::Person
            && class.control.previewable
            || matches!(step.action, ControlAction::SetDefaultAccount { .. });
        let unavailable = settings.and_then(|settings| settings.as_ref().err());
        ControlStepReview {
            id: step.id.clone(),
            control: class.control.id.to_owned(),
            machine: resolved.machine(step).cloned(),
            risk: class.risk,
            expands_access: class.expands_access,
            undoable: class.control.undoable,
            diff: ControlDiff {
                before_hidden: belongs_to_person,
                before,
                after,
                changes,
            },
            available: unavailable.is_none(),
            unavailable_reason: unavailable.cloned(),
        }
    });
    let ids = |batch: &Vec<usize>| -> Vec<String> {
        let steps = batch
            .iter()
            .filter_map(|index| resolved.plan.steps().get(*index));
        steps.map(|step| step.id.clone()).collect()
    };
    ControlPlanReview {
        plan_hash: resolved.plan.plan_hash_hex(),
        highest_risk: resolved.plan.highest_risk(),
        needs_human: resolved.needs_human(),
        batches: resolved.plan.batches().iter().map(ids).collect(),
        steps: steps.collect(),
        plan: resolved.plan.clone(),
        skipped: Vec::new(),
    }
}

/// Nothing ran and no request is open. The answer says which steps a person has to make, and says so plainly.
fn ask_person(review: ControlPlanReview) -> SurfaceResult {
    let above = |step: &&ControlStepReview| step.risk > ControlRiskClass::R0Routine;
    let count = review.steps.iter().filter(above).count();
    let title = format!(
        "Nothing ran. {count} of {} steps are for a person to make in GOAT. No approval card was opened: tell the person what to change, or run the routine steps in a plan of their own.",
        review.steps.len()
    );
    let handoff = Handoff {
        handoff_id: crate::util::new_id("control_plan"),
        approval: Some(Box::new(HandoffApproval::ControlPlan {
            control_plan: review,
        })),
        kind: "control_plan".to_owned(),
        title,
        state: "not_requested".to_owned(),
        expires_at: None,
        target_path: RUN.to_owned(),
    };
    SurfaceResult::needs_human(handoff, None)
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
        "inPlan": control.write == ControlWrite::UpdateSettings
            || PLANNABLE_ACTIONS.contains(&control.id),
    });
    match control.direction {
        ControlDirectionSensitivity::Fixed => {}
        ControlDirectionSensitivity::OnExpands(risk) => out["riskWhenOn"] = json!(risk),
        ControlDirectionSensitivity::OffExpands(risk) => out["riskWhenOff"] = json!(risk),
    }
    if let ControlWrite::Dedicated(how) = control.write {
        out["changedWith"] = json!(how);
    }
    if let Some(reason) = control.local_only_reason {
        out["localOnlyReason"] = json!(reason);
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
        match shown_value(settings, control.id, None) {
            Some(value) => out["value"] = value,
            None if control.access == ControlAccess::Person => out["valueHidden"] = json!(true),
            None => {}
        }
    }
    out
}

// ------------------------------------------------------------------ control.plan and control.run

async fn plan(host: &Host, args: Value) -> Result<SurfaceResult, Refused> {
    let args: ControlPlanArgs = decode(args)?;
    let resolved = Resolved::new(host, &args.plan)?;
    Ok(SurfaceResult::ok(review(host, &resolved).await))
}

/// Everything that can stop a run before its key is reserved: another plan than the hashed one, a step for a person, and
/// a missing approval on any machine of the plan.
pub(crate) async fn precheck_run(
    host: &Host,
    caller: &Caller,
    args: &Value,
) -> Result<(), SurfaceResult> {
    let checked = async {
        let args: ControlRunArgs = decode(args.clone())?;
        let resolved = Resolved::new(host, &args.plan)?;
        resolved.check_hash(args.plan_hash.as_deref())?;
        if resolved.needs_human() {
            return Err(Box::new(ask_person(review(host, &resolved).await)));
        }
        authorize(host, caller, &resolved).await.map(drop)
    };
    checked.await.map_err(|refused| *refused)
}

/// Checks settings.write for every machine of the plan, one after the other: they share the lock of the calling thread.
/// The last guard stays with the caller, so its run cannot end while the steps are sent.
async fn authorize(
    host: &Host,
    caller: &Caller,
    resolved: &Resolved,
) -> Result<Option<OwnedMutexGuard<()>>, Refused> {
    let mut guard = None;
    for machine in resolved.targets() {
        drop(guard.take());
        let target = machine.map(remote_settings::gate_target);
        let checked =
            crate::control::gate::fence_and_authorize_write(host, caller, RUN, target.as_deref());
        guard = Some(checked.await.map_err(Box::new)?);
    }
    Ok(guard)
}

async fn run(host: &Host, caller: &Caller, args: Value) -> Result<SurfaceResult, Refused> {
    let args: ControlRunArgs = decode(args)?;
    let resolved = Resolved::new(host, &args.plan)?;
    resolved.check_hash(args.plan_hash.as_deref())?;
    if resolved.needs_human() {
        return Ok(ask_person(review(host, &resolved).await));
    }
    let _guard = match authorize(host, caller, &resolved).await {
        Ok(guard) => guard,
        // The key is reserved by now, and a kept needs_human would be replayed after the person approved.
        Err(refused) if refused.is_needs_human() => {
            return Err(Box::new(SurfaceResult::err(
                ErrorCode::Conflict,
                "approval_ended",
                "An approval ended before the plan started. Nothing ran. Call control.run again.",
                true,
            )));
        }
        Err(refused) => return Err(refused),
    };
    let store = receipts::store(host);
    // As written: the router keys the call by the same text.
    let request = args.client_request_id.as_str();
    let mut receipt = Receipt {
        run_id: format!(
            "ctl_{}",
            crate::util::stable_id(&[caller.thread_id.as_str(), RUN, request])
        ),
        thread_id: caller.thread_id.to_string(),
        plan_hash: resolved.plan.plan_hash_hex(),
        started_at: crate::util::now_rfc3339(),
        steps: resolved
            .plan
            .steps()
            .iter()
            .zip(&resolved.risks)
            .map(|(step, class)| ReceiptStep {
                id: step.id.clone(),
                control: class.control.id.to_owned(),
                machine: resolved.machine(step).cloned(),
                state: StepState::NotRun,
                after: step.action.after(),
                before: None,
                result: None,
                reason: None,
            })
            .collect(),
    };
    let mut first_error: Option<SurfaceError> = None;
    let mut saved = true;
    for batch in resolved.plan.batches() {
        // Should GOAT stop now, the receipt must not say these steps did not run.
        for index in &batch {
            receipt.steps[*index].state = StepState::Unknown;
        }
        if store.save(&receipt).await.is_err() {
            for index in &batch {
                receipt.steps[*index].state = StepState::NotRun;
            }
            first_error.get_or_insert_with(receipts_unavailable);
            break;
        }
        let sent = batch.iter().map(|index| {
            let step = &resolved.plan.steps()[*index];
            let key = format!("{request}:{}", step.id);
            let key = crate::control::command_key(caller, RUN, &key);
            apply(host, resolved.machine(step), step, key)
        });
        for (index, outcome) in batch.iter().zip(join_all(sent).await) {
            let step = &mut receipt.steps[*index];
            step.state = outcome.state;
            step.before = outcome.before;
            step.result = outcome.result;
            step.reason = outcome.error.as_ref().map(|error| error.reason.clone());
            if let Some(error) = outcome.error {
                first_error.get_or_insert(error);
            }
        }
        saved = store.save(&receipt).await.is_ok();
        if first_error.is_some() {
            break;
        }
    }
    let did_something =
        |step: &ReceiptStep| matches!(step.state, StepState::Applied | StepState::Unknown);
    let started = receipt.steps.iter().any(did_something);
    match first_error {
        Some(error) if !started => Err(Box::new(SurfaceResult::Error { error })),
        failed => {
            let mut out = json!({
                "runId": receipt.run_id,
                "planHash": receipt.plan_hash,
                "state": if failed.is_some() { "partial" } else { "applied" },
                "steps": receipt.steps.iter().map(|step| step_json(step, None)).collect::<Vec<_>>(),
            });
            if let Some(error) = failed {
                out["message"] = json!(error.message);
            }
            if !saved {
                out["receiptSaved"] = json!(false);
            }
            crate::control::redact_host_value(host, &mut out);
            Ok(SurfaceResult::ok(out))
        }
    }
}

fn receipts_unavailable() -> SurfaceError {
    SurfaceError::new(
        ErrorCode::Unavailable,
        "receipt_store_unavailable",
        "GOAT cannot read or write its record of control runs (control-runs.json), so nothing more ran.",
        false,
    )
}

struct Outcome {
    state: StepState,
    before: Option<Value>,
    result: Option<Value>,
    error: Option<SurfaceError>,
}

/// Sends one routine step. The value before and the value read back are kept only for settings agents may read.
async fn apply(
    host: &Host,
    machine: Option<&MachineRef>,
    step: &ActionStep,
    key: String,
) -> Outcome {
    let failed = |before: Option<Value>, refused: SurfaceResult| {
        let error = match refused {
            SurfaceResult::Error { error } => error,
            _ => receipts_unavailable(),
        };
        let unknown = matches!(error.code, ErrorCode::UnknownOutcome | ErrorCode::Timeout)
            || error.reason == "unknown_outcome";
        Outcome {
            state: if unknown {
                StepState::Unknown
            } else {
                StepState::Failed
            },
            before,
            result: None,
            error: Some(error),
        }
    };
    let update = match &step.action {
        ControlAction::UpdateSetting(update) => update,
        // Every other action is above R0, so a run never gets here with one.
        _ => return failed(None, invalid_params("this action needs a person")),
    };
    let before = match settings_of(host, machine).await {
        Ok(settings) => shown_value(&settings, update.key(), Some(update.value())),
        Err(refused) => return failed(None, refused),
    };
    if before.as_ref() == Some(update.value()) {
        return Outcome {
            state: StepState::Unchanged,
            result: before.clone(),
            before,
            error: None,
        };
    }
    let frame = match frame_for(update, key) {
        Ok(frame) => frame,
        Err(refused) => return failed(before, *refused),
    };
    let sent = match machine {
        Some(machine) => Box::pin(remote_settings::call_remote(host, machine, frame))
            .await
            .map(drop),
        None => WsHost::command(host, frame)
            .await
            .map(drop)
            .map_err(|error| crate::control::command_error_to_surface(host, error)),
    };
    if let Err(refused) = sent {
        return failed(before, refused);
    }
    let settings = settings_of(host, machine).await.ok();
    Outcome {
        state: StepState::Applied,
        before,
        result: settings.and_then(|now| shown_value(&now, update.key(), Some(update.value()))),
        error: None,
    }
}

fn frame_for(update: &SettingUpdate, key: String) -> Result<ClientFrame, Refused> {
    let patch = Map::from_iter([(update.key().to_owned(), update.value().clone())]);
    let frame = if rules::is_agent_writable(update.key()) {
        rules::build_update_frame("mcp".to_owned(), key, &patch)
    } else {
        // Only a person's setting whose safe direction is routine, such as finalConfirm on.
        rules::build_human_update_frame("mcp".to_owned(), key, &patch)
    };
    frame.map_err(|error| Box::new((*error).into()))
}

// ------------------------------------------------------------------ control.status and control.undo

/// Whether a setting still has the value the run left. None when it cannot be told or is not the agent's to see.
fn holds(step: &ReceiptStep, now: &Snapshots) -> Option<bool> {
    let machine = step.machine.as_ref().map(|machine| machine.node_id.clone());
    let settings = now.get(&machine)?.as_ref().ok()?;
    let result = step.result.as_ref()?;
    Some(shown_value(settings, &step.control, Some(&step.after))? == *result)
}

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
                "steps": steps.map(|step| step_json(step, holds(step, &now))).collect::<Vec<_>>(),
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
    let thread = caller.thread_id.as_str();
    receipts::store(host)
        .of_thread(thread)
        .await
        .map_err(|_| Box::new(receipts_unavailable().into()))
}

/// The step that takes step back, or why there is none.
fn reverse(host: &Host, step: &ReceiptStep, now: &Snapshots) -> Result<ActionStep, &'static str> {
    match step.state {
        StepState::Applied => {}
        StepState::Unknown => return Err("outcome_unknown"),
        StepState::Unchanged | StepState::Failed | StepState::NotRun => return Err("not_applied"),
    }
    let control = goat2_contracts::control(&step.control).ok_or("not_undoable")?;
    if !control.undoable {
        return Err("not_undoable");
    }
    let value = if rules::is_agent_writable(control.id) {
        match holds(step, now) {
            Some(true) => {}
            Some(false) => return Err("changed_since"),
            None => return Err("not_checked"),
        }
        let before = step.before.clone().ok_or("not_checked")?;
        let mut shown = before.clone();
        crate::control::redact_host_value(host, &mut shown);
        // A linked machine hides secrets before it answers, so its text can hold the mark already.
        if shown != before || before.to_string().contains("[REDACTED") {
            return Err("holds_a_secret");
        }
        before
    } else {
        // What a person's switch was before stays hidden. Its reverse is the other position, and a person decides.
        let on = step.after.as_bool().ok_or("belongs_to_person")?;
        json!(!on)
    };
    let update = SettingUpdate::new(control.id, value).map_err(|_| "not_undoable")?;
    Ok(ActionStep {
        id: step.id.clone(),
        host: step.machine.as_ref().map(|m| m.node_id.clone()),
        action: ControlAction::UpdateSetting(update),
    })
}

async fn undo(host: &Host, caller: &Caller, args: Value) -> Result<SurfaceResult, Refused> {
    let args: ControlUndoArgs = decode(args)?;
    let mut receipts = own_receipts(host, caller).await?;
    receipts.retain(|receipt| receipt.run_id == args.run_id);
    let receipt = receipts.first().ok_or_else(run_not_found)?;
    let now = snapshots(host, machines_of(&receipts)).await;
    let mut steps = Vec::new();
    let mut skipped = Vec::new();
    for step in receipt.steps.iter().rev() {
        match reverse(host, step, &now) {
            Ok(step) => steps.push(step),
            Err(reason) => skipped.push(ControlSkippedStep {
                id: step.id.clone(),
                reason: reason.to_owned(),
            }),
        }
    }
    if steps.is_empty() {
        let mut error = SurfaceError::new(
            ErrorCode::FailedPrecondition,
            "nothing_to_undo",
            "No step of this run can be taken back.",
            false,
        );
        error.details = Some(json!({ "skipped": skipped }));
        return Err(Box::new(error.into()));
    }
    let plan = ActionPlan::new(steps, 1).map_err(|error| PlanRefused::from(error).0)?;
    let resolved = Resolved::new(host, &plan)?;
    let mut review = review(host, &resolved).await;
    review.skipped = skipped;
    if review.needs_human {
        return Ok(ask_person(review));
    }
    let next = NextCall {
        after: "now".to_owned(),
        path: RUN.to_owned(),
        args: None,
    };
    let mut out = json!(review);
    out["next"] = json!(next);
    Ok(SurfaceResult::ok(out))
}
