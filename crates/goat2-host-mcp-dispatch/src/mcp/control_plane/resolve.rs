//! A plan on this fleet's real machines: names become machine ids, an account named by its address becomes an entry, and
//! a step that cannot run is refused before anybody is asked.

use std::collections::BTreeMap;

use goat2_contracts::human_approval::ApprovalRiskClass;
use goat2_contracts::{
    AccountSelector, ActionPlan, ActionRisk, ActionStep, BotId, ControlAction, ControlFrame,
    ControlRiskClass, ExpectedAccount, MachineRef, PlanError, ThreadId,
};

use super::{Refused, invalid};
use crate::api::{Caller, ErrorCode, SurfaceResult, WsHost};
use crate::control::remote_settings;
use crate::control::settings as rules;
use crate::core::Host;
use crate::providers::account_identity::{AccountExpectation, AccountMatchOutcome};

/// A plan whose hosts are machine ids, with those machines and the class of every step.
#[derive(Clone)]
pub(super) struct Resolved {
    pub plan: ActionPlan,
    pub machines: BTreeMap<String, MachineRef>,
    pub risks: Vec<ActionRisk>,
    /// What each step acts on by its own name, where it has one: a bot, a thread, a machine, an account.
    pub names: Vec<Option<String>>,
}

struct PlanRefused(Refused);

impl From<PlanError> for PlanRefused {
    fn from(error: PlanError) -> Self {
        Self(invalid(error.to_string()))
    }
}

impl Resolved {
    pub fn new(host: &Host, plan: &ActionPlan) -> Result<Self, Refused> {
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
        let mut steps = plan.steps().to_vec();
        for step in &mut steps {
            find_account(host, step)?;
        }
        let plan =
            ActionPlan::new(steps, plan.max_parallel()).map_err(|e| PlanRefused::from(e).0)?;
        let mut risks = Vec::with_capacity(plan.steps().len());
        let mut names = Vec::with_capacity(plan.steps().len());
        for step in plan.steps() {
            risks.push(step.action.classify().map_err(|e| PlanRefused::from(e).0)?);
            check_value(&step.action)?;
            names.push(name_of(host, step)?);
        }
        Ok(Self {
            plan,
            machines,
            risks,
            names,
        })
    }

    pub fn needs_human(&self) -> bool {
        (self.risks.iter()).any(|class| class.risk > ControlRiskClass::R0Routine)
    }

    /// The class a person approves the whole plan as.
    pub fn approval_class(&self) -> ApprovalRiskClass {
        approval_class(self.plan.highest_risk())
    }

    pub fn machine(&self, step: &ActionStep) -> Option<&MachineRef> {
        self.machines.get(step.host.as_deref()?)
    }

    /// This machine (None) and the linked ones the plan touches, each once.
    pub fn targets(&self) -> Vec<Option<&MachineRef>> {
        let here = self.plan.steps().iter().any(|step| step.host.is_none());
        let here = here.then_some(None);
        here.into_iter()
            .chain(self.machines.values().map(Some))
            .collect()
    }

    pub fn check_hash(&self, expected: Option<&str>) -> Result<(), Refused> {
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

    /// The thread that asks cannot be deleted by its own plan: its run would have to end first.
    pub fn check_caller(&self, caller: &Caller) -> Result<(), Refused> {
        let own = |step: &ActionStep| {
            matches!(&step.action, ControlAction::InvokeControlFrame {
                frame: ControlFrame::DeleteThread { thread_id },
            } if thread_id == caller.thread_id.as_str())
        };
        if self.plan.steps().iter().any(own) {
            return Err(invalid("a thread cannot delete itself"));
        }
        Ok(())
    }
}

pub(super) fn approval_class(risk: ControlRiskClass) -> ApprovalRiskClass {
    match risk {
        ControlRiskClass::R0Routine | ControlRiskClass::R1Person => ApprovalRiskClass::R1,
        ControlRiskClass::R2Sensitive => ApprovalRiskClass::R2,
        ControlRiskClass::R3Destructive => ApprovalRiskClass::R3,
        ControlRiskClass::R4TrustRoot => ApprovalRiskClass::R4,
    }
}

/// The same value rules as environment.settings_update for a setting agents write, and the person's for the rest.
fn check_value(action: &ControlAction) -> Result<(), Refused> {
    let ControlAction::UpdateSetting(update) = action else {
        return Ok(());
    };
    let (key, value) = (update.key(), update.value());
    // GOAT takes this one only from the person's own device, and neither a click on a card nor an Undo proves which
    // device it came from.
    if key == "vaultFenceEnabled" {
        return Err(Box::new(SurfaceResult::err(
            ErrorCode::PermissionDenied,
            "not_allowed",
            "A person turns the Vault fence on or off themselves, in Settings on that computer or on a phone paired with it. Nobody was asked and nothing ran.",
            false,
        )));
    }
    let checked = if rules::is_agent_writable(key) {
        rules::validate_value_for_key(key, value)
    } else {
        rules::validate_human_value_for_key(key, value)
    };
    checked.map_err(|error| Box::new((*error).into()))
}

/// Compares the account a switch on this machine means with the ones here, and fills in the entry when the step names
/// only the address. A linked machine compares its own accounts when it writes.
fn find_account(host: &Host, step: &mut ActionStep) -> Result<(), Refused> {
    let remote = step.host.is_some();
    let ControlAction::SetDefaultAccount {
        driver,
        instance_id,
        expected: Some(expected),
    } = &mut step.action
    else {
        return Ok(());
    };
    if remote {
        return match instance_id {
            Some(_) => Ok(()),
            None => Err(invalid(
                "name the instanceId of an account on a linked machine; provider.list with host shows them",
            )),
        };
    }
    let outcome = compare(host, driver, expected)?;
    if let Some((reason, message)) = outcome.refusal() {
        return Err(Box::new(SurfaceResult::err(
            ErrorCode::FailedPrecondition,
            reason,
            message,
            false,
        )));
    }
    if let AccountMatchOutcome::Matched { instance_id: found } = outcome {
        instance_id.get_or_insert(found);
    }
    Ok(())
}

fn compare(
    host: &Host,
    driver: &str,
    expected: &ExpectedAccount,
) -> Result<AccountMatchOutcome, Refused> {
    let expected = AccountExpectation::new(&expected.email, expected.account_id.as_deref())
        .ok_or_else(|| invalid("expected.email must be the full address of the account"))?;
    let selector = AccountSelector::driver(driver);
    Ok(host
        .providers_service()
        .find_expected_account(&selector, &expected))
}

/// The name of what a step acts on. A target that is not there is refused, so nobody approves a step that cannot run.
fn name_of(host: &Host, step: &ActionStep) -> Result<Option<String>, Refused> {
    let ControlAction::InvokeControlFrame { frame } = &step.action else {
        return Ok(None);
    };
    let missing = |what: &str| {
        Box::new(SurfaceResult::err(
            ErrorCode::NotFound,
            "not_found",
            format!("There is no such {what} on this machine."),
            false,
        ))
    };
    if step.host.is_some() {
        return match frame {
            ControlFrame::SetMachineEnabled { .. }
            | ControlFrame::ForgetMachine { .. }
            | ControlFrame::DeleteThread { .. } => Err(invalid(
                "machines and threads are changed on this machine only; leave out host",
            )),
            _ => Ok(None),
        };
    }
    match frame {
        ControlFrame::SetMachineEnabled { node_id, .. }
        | ControlFrame::ForgetMachine { node_id } => machine_name(host, node_id)
            .map(Some)
            .ok_or_else(|| missing("linked machine")),
        ControlFrame::RemoveMcpServer { name } => {
            let known = host.settings_store().get().mcp_servers.contains_key(name);
            known.then_some(None).ok_or_else(|| missing("MCP server"))
        }
        ControlFrame::DeleteProviderInstance { instance_id } => {
            let instance = host.providers_service().instance(instance_id);
            let instance = instance.ok_or_else(|| missing("account"))?;
            Ok(instance.display_name)
        }
        ControlFrame::DeleteBot { bot_id } => (host.bot(&BotId::new(bot_id.as_str())))
            .map(|bot| Some(bot.name))
            .ok_or_else(|| missing("bot")),
        ControlFrame::DeleteThread { thread_id } => {
            (host.store().card(&ThreadId::new(thread_id.as_str())))
                .map(|card| Some(card.title.to_string()))
                .ok_or_else(|| missing("thread"))
        }
    }
}

fn machine_name(host: &Host, node_id: &str) -> Option<String> {
    let members = (host.mesh_state()).with_pen_links(|links| links.map(|l| l.bound_members()));
    let (_, _, name) = members?.into_iter().find(|(_, id, _)| id == node_id)?;
    Some(name)
}

/// The machine a step without host runs on, for people.
pub(super) fn this_machine(host: &Host) -> MachineRef {
    WsHost::this_machine(host).unwrap_or_else(|| MachineRef {
        node_id: "local".to_owned(),
        name: goat2_fleet::label::machine_label(),
    })
}
