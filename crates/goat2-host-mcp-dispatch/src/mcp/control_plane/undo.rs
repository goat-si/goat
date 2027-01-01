//! The plan that takes a run back. Which account was the default before is kept for the person's own Undo only.

use goat2_contracts::{
    ActionPlan, ActionStep, ControlAction, ControlFrame, ControlSkippedStep, HostSettings,
    SettingUpdate,
};
use serde_json::{Value, json};

use super::approval::Kept;
use super::receipts::{Receipt, ReceiptStep, StepState};
use super::review::{Snapshots, machine_enabled, shown_value};
use super::{Refused, invalid};
use crate::api::{ErrorCode, SurfaceError};
use crate::core::Host;
use crate::providers::account_moves::default_account;

/// Whether a setting still has the value the run left. None when it cannot be told.
pub(super) fn holds(step: &ReceiptStep, now: &Snapshots) -> Option<bool> {
    let machine = step.machine.as_ref().map(|machine| machine.node_id.clone());
    let settings = now.get(&machine)?.as_ref().ok()?;
    holds_in(step, settings)
}

fn holds_in(step: &ReceiptStep, settings: &HostSettings) -> Option<bool> {
    let result = step.result.as_ref().filter(|result| !is_hidden(result))?;
    Some(shown_value(settings, &step.control, Some(&step.after))? == *result)
}

/// Whether a saved value lost a secret, so nothing can be compared with it or set back to it.
fn is_hidden(value: &Value) -> bool {
    let text = value.to_string();
    text.contains("[REDACTED") || text.contains("[hidden:")
}

fn step_back(step: &ReceiptStep, action: ControlAction) -> ActionStep {
    ActionStep {
        id: step.id.clone(),
        host: step.machine.as_ref().map(|m| m.node_id.clone()),
        action,
    }
}

fn setting(step: &ReceiptStep, value: Value) -> Result<ActionStep, &'static str> {
    // This one is cleared with an empty text, and it reads as null then.
    let cleared = value.is_null() && step.control == "publicWebhookBaseUrl";
    let value = if cleared { json!("") } else { value };
    let update = SettingUpdate::new(&step.control, value).map_err(|_| "not_undoable")?;
    Ok(step_back(step, ControlAction::UpdateSetting(update)))
}

fn undoable(step: &ReceiptStep) -> Result<(), &'static str> {
    match step.state {
        StepState::Applied => {}
        StepState::Unknown => return Err("outcome_unknown"),
        StepState::Unchanged | StepState::Failed | StepState::NotRun => return Err("not_applied"),
    }
    let control = goat2_contracts::control(&step.control).ok_or("not_undoable")?;
    control.undoable.then_some(()).ok_or("not_undoable")
}

fn other_position(host: &Host, step: &ReceiptStep) -> Result<ActionStep, &'static str> {
    let frame: ControlFrame =
        serde_json::from_value(step.after.clone()).map_err(|_| "not_undoable")?;
    let ControlFrame::SetMachineEnabled { node_id, enabled } = frame else {
        return Err("not_undoable");
    };
    if machine_enabled(host, &node_id) != Some(enabled) {
        return Err("changed_since");
    }
    let frame = ControlFrame::SetMachineEnabled {
        node_id,
        enabled: !enabled,
    };
    Ok(step_back(step, ControlAction::InvokeControlFrame { frame }))
}

/// The step that takes step back for an agent, or why there is none.
pub(super) fn for_agent(
    host: &Host,
    step: &ReceiptStep,
    now: &Snapshots,
) -> Result<ActionStep, &'static str> {
    undoable(step)?;
    match step.control.as_str() {
        "set_machine_enabled" => return other_position(host, step),
        // Which account was the default before is the person's to know.
        "patch_provider_accounts" => return Err("belongs_to_person"),
        _ => {}
    }
    if [&step.before, &step.result]
        .into_iter()
        .flatten()
        .any(is_hidden)
    {
        return Err("holds_a_secret");
    }
    match holds(step, now) {
        Some(true) => {}
        Some(false) => return Err("changed_since"),
        None => return Err("not_checked"),
    }
    let before = step.before.clone().ok_or("not_checked")?;
    let mut shown = before.clone();
    crate::control::redact_host_value(host, &mut shown);
    if shown != before {
        return Err("holds_a_secret");
    }
    setting(step, before)
}

/// The step that takes step back for the person. settings are the ones of its machine now, None when they were not
/// read. Without them the answer only says whether a way back is known.
pub(super) fn for_person(
    host: &Host,
    step: &ReceiptStep,
    kept: Option<&Kept>,
    settings: Option<&HostSettings>,
) -> Result<ActionStep, &'static str> {
    undoable(step)?;
    let still = |left: &Value, now: Option<Value>| match settings {
        Some(_) if now.as_ref() != Some(left) => Err("changed_since"),
        _ => Ok(()),
    };
    match step.control.as_str() {
        "set_machine_enabled" => return other_position(host, step),
        "patch_provider_accounts" => {
            // Kept in memory only, so it is gone after a restart.
            let kept = kept.ok_or("not_kept")?;
            let driver = step.after["driver"].as_str().ok_or("not_undoable")?;
            still(
                &kept.left,
                settings.map(|now| json!(default_account(now, driver))),
            )?;
            if kept.before == kept.left {
                return Err("not_applied");
            }
            let instance_id = kept.before.as_str().ok_or("not_undoable")?;
            return Ok(step_back(
                step,
                ControlAction::SetDefaultAccount {
                    driver: driver.to_owned(),
                    instance_id: Some(instance_id.to_owned()),
                    expected: None,
                },
            ));
        }
        _ => {}
    }
    let saved = || step.before.clone().zip(step.result.clone());
    let kept = kept.map(|kept| (kept.before.clone(), kept.left.clone()));
    let (before, left) = kept.or_else(saved).ok_or("not_checked")?;
    // A linked machine hides secrets before it answers, so its text can hold the mark already.
    if is_hidden(&before) || is_hidden(&left) {
        return Err("holds_a_secret");
    }
    let now = settings.and_then(|now| shown_value(now, &step.control, Some(&step.after)));
    still(&left, now)?;
    setting(step, before)
}

/// The reverse plan of receipt, last step first, and what it leaves out.
pub(super) fn plan(
    receipt: &Receipt,
    reverse: impl Fn(&ReceiptStep) -> Result<ActionStep, &'static str>,
) -> Result<(ActionPlan, Vec<ControlSkippedStep>), Refused> {
    let mut steps = Vec::new();
    let mut skipped = Vec::new();
    for step in receipt.steps.iter().rev() {
        match reverse(step) {
            Ok(step) => steps.push(step),
            Err(reason) => skipped.push(ControlSkippedStep {
                id: step.id.clone(),
                reason: reason.to_owned(),
            }),
        }
    }
    if steps.is_empty() {
        let error = SurfaceError::new(
            ErrorCode::FailedPrecondition,
            "nothing_to_undo",
            "No step of this run can be taken back.",
            false,
        );
        let error = error.with_details(json!({ "skipped": skipped }));
        return Err(Box::new(error.into()));
    }
    let plan = ActionPlan::new(steps, 1).map_err(|error| invalid(error.to_string()))?;
    Ok((plan, skipped))
}
