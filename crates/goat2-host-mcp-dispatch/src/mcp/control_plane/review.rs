//! What a plan would change, read fresh from every machine it touches.

use std::collections::BTreeMap;

use futures_util::future::join_all;
use goat2_contracts::{
    ControlAccess, ControlAction, ControlDiff, ControlPlanReview, ControlStepReview, HostSettings,
    MachineRef,
};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use super::Refused;
use super::fleet;
use super::resolve::Resolved;
use crate::api::SurfaceResult;
use crate::control::preflight::FleetPreflightReport;
use crate::control::remote_settings;
use crate::control::settings as rules;
use crate::core::Host;
use crate::providers::account_moves::default_account;

/// The settings of this machine (None) or a linked one.
pub(super) async fn settings_of(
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

/// The settings of each machine by id (None: this one), or why they could not be read.
pub(super) type Snapshots = BTreeMap<Option<String>, Result<HostSettings, String>>;

pub(super) async fn snapshots(host: &Host, targets: Vec<Option<&MachineRef>>) -> Snapshots {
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
pub(super) fn shown_value(
    settings: &HostSettings,
    key: &str,
    patch: Option<&Value>,
) -> Option<Value> {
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

/// The value of any setting, a person's included. It stays inside the host. The file leaves some settings out at their
/// defaults, and those are found by reading each empty value back.
pub(super) fn private_value(settings: &HostSettings, key: &str) -> Option<Value> {
    if let Some(value) = json!(settings).get(key) {
        return Some(value.clone());
    }
    // Left out at a default that is not empty.
    match key {
        "artifactStorageLimitGiB" => return Some(json!(settings.artifact_storage_limit_gib)),
        "projectServerIdleMinutes" => return Some(json!(settings.project_server_idle_minutes)),
        "projectServerMaxPerProject" => {
            return Some(json!(settings.project_server_max_per_project));
        }
        "projectServerMaxGlobal" => return Some(json!(settings.project_server_max_global)),
        "projectServerMemoryCapMiB" => {
            return Some(json!(settings.project_server_memory_cap_mib));
        }
        _ => {}
    }
    let empty = [json!(null), json!(true), json!(false), json!([]), json!({})];
    empty.into_iter().find(|value| {
        serde_json::from_value::<HostSettings>(json!({ key: value }))
            .is_ok_and(|read| json!(read).get(key).is_none())
    })
}

/// Everything a decision about a plan rests on, read at one moment.
pub(super) struct Look {
    pub settings: Snapshots,
    pub fleet: Option<FleetPreflightReport>,
    /// Which steps go out together, by index.
    pub order: Vec<Vec<usize>>,
}

impl Look {
    pub async fn take(host: &Host, resolved: &Resolved) -> Self {
        let fleet = fleet::check(host, resolved).await;
        let held = fleet::held(fleet.as_ref());
        let is_held = |machine: &Option<&MachineRef>| {
            machine.is_some_and(|machine| held.contains_key(machine.node_id.as_str()))
        };
        let (away, reachable): (Vec<_>, Vec<_>) = resolved.targets().into_iter().partition(is_held);
        let mut settings = snapshots(host, reachable).await;
        for machine in away.into_iter().flatten() {
            let id = machine.node_id.as_str();
            let reason = held.get(id).copied().unwrap_or("unavailable");
            settings.insert(Some(id.to_owned()), Err(reason.to_owned()));
        }
        let order = fleet::order(&resolved.plan, fleet.as_ref());
        Self {
            settings,
            fleet,
            order,
        }
    }

    pub fn refuse_blocked(&self) -> Result<(), Refused> {
        fleet::refuse_blocked(self.fleet.as_ref())
    }

    /// Changes whenever a value the plan replaces changes, a person's hidden one too. 53 bits of a hash, which every
    /// client can read as a number.
    pub fn revision(&self, host: &Host, resolved: &Resolved) -> u64 {
        let state: Vec<Value> = (resolved.plan.steps().iter().zip(&resolved.names))
            .map(|(step, name)| match self.settings.get(&step.host) {
                Some(Ok(settings)) => json!([name, current(host, settings, &step.action)]),
                Some(Err(reason)) => json!([name, null, reason]),
                None => json!([name]),
            })
            .collect();
        let hash = Sha256::digest(json!(state).to_string().as_bytes());
        let mut first = [0; 8];
        first.copy_from_slice(&hash[..8]);
        u64::from_be_bytes(first) >> 11
    }
}

/// What a step would replace, for comparing only.
fn current(host: &Host, settings: &HostSettings, action: &ControlAction) -> Value {
    match action {
        ControlAction::UpdateSetting(update) => {
            private_value(settings, update.key()).unwrap_or(Value::Null)
        }
        ControlAction::SetDefaultAccount { driver, .. } => {
            json!(default_account(settings, driver))
        }
        ControlAction::EnsureProviderAccount { .. } => Value::Null,
        ControlAction::InvokeControlFrame { frame } => match frame {
            goat2_contracts::ControlFrame::SetMachineEnabled { node_id, .. } => {
                json!(machine_enabled(host, node_id))
            }
            goat2_contracts::ControlFrame::RemoveMcpServer { name } => {
                json!(settings.mcp_servers.get(name))
            }
            _ => Value::Null,
        },
    }
}

pub(super) fn machine_enabled(host: &Host, node_id: &str) -> Option<bool> {
    (host.mesh_state()).with_pen_links(|links| links.and_then(|l| l.machine_enabled(node_id)))
}

pub(super) fn review(host: &Host, resolved: &Resolved, look: &Look) -> ControlPlanReview {
    let steps = resolved.plan.steps().iter().zip(&resolved.risks);
    let steps = steps.map(|(step, class)| {
        let settings = look.settings.get(&step.host);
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
        let steps = (batch.iter()).filter_map(|index| resolved.plan.steps().get(*index));
        steps.map(|step| step.id.clone()).collect()
    };
    ControlPlanReview {
        plan_hash: resolved.plan.plan_hash_hex(),
        highest_risk: resolved.plan.highest_risk(),
        needs_human: resolved.needs_human(),
        batches: look.order.iter().map(ids).collect(),
        steps: steps.collect(),
        plan: resolved.plan.clone(),
        skipped: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use goat2_contracts::{CONTROL_REGISTRY, ControlWrite};

    /// An approval and an Undo compare this value, so a setting without one could change unseen.
    #[test]
    fn every_setting_of_a_plan_has_a_value_to_compare_at_its_default() {
        let settings = HostSettings::default();
        let missing: Vec<&str> = (CONTROL_REGISTRY.iter())
            .filter(|control| control.write == ControlWrite::UpdateSettings)
            .map(|control| control.id)
            .filter(|key| private_value(&settings, key).is_none())
            .collect();
        // Nobody has decided these yet. There is no value to go back to, and the first one is seen as a change.
        assert_eq!(missing, ["worktreeCleanup", "lanConnections", "directMode"]);
    }
}
