//! The words of a control plan's approval card. The host writes all of them from the plan it will run. The card is in
//! the thread's log, which agents can read, so secrets are written as marks.

use goat2_contracts::human_approval::{
    ApprovalDisplayField, ApprovalRiskClass, MAX_DISPLAY_FIELDS, MAX_DISPLAY_VALUE_CHARS,
};
use goat2_contracts::limits::REQUEST_CONTEXT_MAX_CHARS;
use goat2_contracts::{
    ControlAction, ControlFrame, ControlPlanReview, ControlStepReview, MachineRef,
};
use serde_json::Value;

use super::Refused;
use super::resolve::Resolved;
use crate::api::{ErrorCode, SurfaceResult};

pub(super) const HERE: &str = "This machine";
/// Room for the machine list, the risk, the hash and the choices next to the steps.
const MAX_STEPS_CHARS: usize = REQUEST_CONTEXT_MAX_CHARS - 1200;

/// Text that shows every character it has: one that hides or reorders text, and a space after a space, is written as
/// its number.
pub(super) fn visible(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        let plain = c == ' ' && !out.ends_with(' ')
            || c != ' '
                && goat2_contracts::human_approval::check_text("value", &c.to_string(), 1).is_ok();
        if plain {
            out.push(c);
        } else {
            out.push_str(&format!("\\u{{{:x}}}", u32::from(c)));
        }
    }
    out
}

/// The name of a machine for people. macOS puts no-break spaces into the names it gives, and they show as spaces.
pub(super) fn label(machine: &MachineRef) -> String {
    visible(&machine.name.replace('\u{a0}', " "))
}

pub(super) fn machine_name(review: &ControlStepReview) -> String {
    (review.machine.as_ref()).map_or_else(|| HERE.to_owned(), label)
}

fn change(action: &ControlAction, name: Option<&str>, review: &ControlStepReview) -> String {
    let named = |what: &str, id: &str| match name {
        Some(name) if name != id => format!("{what} \"{name}\" ({id})"),
        _ => format!("{what} \"{id}\""),
    };
    match action {
        ControlAction::UpdateSetting(_) => {
            let before = match &review.diff.before {
                Some(before) => before.to_string(),
                None => "(value not read)".to_owned(),
            };
            format!("{before} \u{2192} {}", review.diff.after)
        }
        ControlAction::EnsureProviderAccount {
            driver,
            instance_id,
        } => format!("add the {driver} account \"{instance_id}\" if it is not there"),
        ControlAction::SetDefaultAccount {
            driver,
            instance_id,
            expected,
        } => {
            let entry = instance_id.as_deref().unwrap_or_default();
            let account = match expected {
                Some(expected) => format!(", only while it is signed in as {}", expected.masked()),
                None => String::new(),
            };
            format!("new {driver} work uses the account \"{entry}\"{account}")
        }
        ControlAction::InvokeControlFrame { frame } => match frame {
            ControlFrame::SetMachineEnabled { node_id, enabled } => {
                let turn = if *enabled { "turn on" } else { "turn off" };
                named(&format!("{turn} the machine"), node_id)
            }
            ControlFrame::ForgetMachine { node_id } => named("unlink the machine", node_id),
            ControlFrame::RemoveMcpServer { name } => named("remove the MCP server", name),
            ControlFrame::DeleteProviderInstance { instance_id } => {
                named("remove the account", instance_id)
            }
            ControlFrame::DeleteBot { bot_id } => named("delete the bot", bot_id),
            ControlFrame::DeleteThread { thread_id } => named("delete the thread", thread_id),
            ControlFrame::Listed(listed) => {
                let mut args = review.diff.after.clone();
                if let Some(args) = args.as_object_mut() {
                    args.remove("type");
                }
                let summary = goat2_contracts::control(listed.id()).and_then(|c| c.summary);
                let what = name.map_or_else(String::new, |name| format!(" \"{name}\""));
                format!("{}{what} {args}", summary.unwrap_or_default())
            }
        },
    }
}

/// One line for each step, whole. A plan that does not fit is refused: nobody approves what the card cut off.
pub(super) fn fields(
    resolved: &Resolved,
    review: &ControlPlanReview,
) -> Result<Vec<ApprovalDisplayField>, Refused> {
    let mut fields = Vec::with_capacity(review.steps.len());
    let mut length = 0;
    let steps = resolved.plan.steps().iter().zip(&resolved.names);
    for (index, ((step, name), shown)) in steps.zip(&review.steps).enumerate() {
        let change = change(&step.action, name.as_deref(), shown);
        let field = ApprovalDisplayField {
            label: format!("{}. {}", index + 1, shown.control),
            value: format!("{}: {}", machine_name(shown), visible(&change)),
        };
        length += line(&field).chars().count() + 1;
        if length > MAX_STEPS_CHARS
            || index >= MAX_DISPLAY_FIELDS
            || field.value.chars().count() > MAX_DISPLAY_VALUE_CHARS
        {
            return Err(Box::new(SurfaceResult::err(
                ErrorCode::InvalidRequest,
                "plan_too_large_to_show",
                "An approval card cannot show every change of this plan in full, so nobody was asked. Split it into smaller plans, with long texts in a plan of routine steps.",
                false,
            )));
        }
        fields.push(field);
    }
    Ok(fields)
}

fn line(field: &ApprovalDisplayField) -> String {
    format!("{} \u{2014} {}", field.label, field.value)
}

fn risk_words(risk: ApprovalRiskClass) -> &'static str {
    match risk {
        ApprovalRiskClass::R1 => "R1, a personal setting",
        ApprovalRiskClass::R2 => "R2, sensitive",
        ApprovalRiskClass::R3 => "R3, cannot be undone",
        ApprovalRiskClass::R4 => "R4, trust",
    }
}

pub(super) struct Card {
    pub summary: String,
    /// The changes, one a line.
    pub detail: String,
    /// What each button does.
    pub choices: String,
    pub plan_hash: String,
}

pub(super) fn card(
    review: &ControlPlanReview,
    risk: ApprovalRiskClass,
    fields: &[ApprovalDisplayField],
    lease: Option<&[ApprovalDisplayField]>,
) -> Card {
    let mut machines: Vec<String> = Vec::new();
    for step in &review.steps {
        let name = machine_name(step);
        if !machines.contains(&name) {
            machines.push(name);
        }
    }
    let more = machines.len().saturating_sub(6);
    machines.truncate(6);
    let mut machines = machines.join(", ");
    if more > 0 {
        machines.push_str(&format!(" and {more} more"));
    }
    let count = review.steps.len();
    let changes = if count == 1 { "change" } else { "changes" };
    let mut detail = format!("Machines: {machines}\nRisk: {}\n", risk_words(risk));
    for field in fields {
        detail.push_str(&line(field));
        detail.push('\n');
    }
    detail.push_str(&format!("Plan: {}", review.plan_hash));
    let mut choices = "Approve: GOAT makes exactly these changes now, once.".to_owned();
    if let Some(lease) = lease {
        choices.push_str(&format!(" {LEASE_LABEL}: for the next hour this task may also do this without asking, as shown in Settings > Agent approvals: "));
        let grants: Vec<String> = lease
            .iter()
            .skip(1)
            .map(|field| format!("{}, {}", field.label, field.value))
            .collect();
        choices.push_str(&grants.join("; "));
        choices.push('.');
    }
    choices.push_str(" Decline: nothing changes.");
    Card {
        summary: format!("Let this agent make {count} {changes} to GOAT?"),
        detail,
        choices,
        plan_hash: review.plan_hash.clone(),
    }
}

pub(super) const LEASE_LABEL: &str = "Approve and allow for 1 hour";

/// One line of a receipt: what the step left behind.
pub(super) fn value_text(value: &Value) -> String {
    let text = visible(&value.to_string());
    if text.chars().count() <= 200 {
        return text;
    }
    let start: String = text.chars().take(199).collect();
    format!("{start}\u{2026}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_shows_its_spaces_and_everything_that_hides() {
        let name = |name: &str| {
            label(&MachineRef {
                node_id: "n".into(),
                name: name.into(),
            })
        };
        assert_eq!(
            name("Jun\u{2019}s MacBook\u{a0}Pro (2)"),
            "Jun\u{2019}s MacBook Pro (2)"
        );
        assert_eq!(name("Mac\u{202e}oiduts"), "Mac\\u{202e}oiduts");
    }
}
