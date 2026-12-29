use serde::{Deserialize, Serialize};

/// `machine.status` (`goat_machine_status`) arguments.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MachineStatusArgs {
    #[serde(default)]
    pub node_id: Option<String>,
}

/// `machine.connect` (`goat_machine_connect`) arguments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MachineConnectArgs {
    pub node_id: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub interest: Option<String>,
    pub client_request_id: String,
}

/// `machine.trust` (`goat_machine_trust`) arguments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MachineTrustArgs {
    pub pen_node_id: String,
    pub device_id: String,
    pub client_request_id: String,
}

/// `machine.forget` (`goat_machine_forget`) arguments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MachineForgetArgs {
    pub node_id: String,
    pub client_request_id: String,
}

/// `machine.cordon` (`goat_machine_cordon`) arguments. Pass `host` (a device id, Pen node id or unique
/// name) or `nodeId`; a bound remote machine cordons itself and reports it to every hub (#4438).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MachineCordonArgs {
    #[serde(default)]
    pub node_id: Option<String>,
    #[serde(default)]
    pub host: Option<String>,
    pub client_request_id: String,
}

/// `machine.uncordon` (`goat_machine_uncordon`) arguments. Pass `host` (a device id, Pen node id or unique
/// name) or `nodeId`; a bound remote machine returns to active itself and reports it to every hub (#4438).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MachineUncordonArgs {
    #[serde(default)]
    pub node_id: Option<String>,
    #[serde(default)]
    pub host: Option<String>,
    pub client_request_id: String,
}

/// `machine.drain` (`goat_machine_drain`) arguments. Pass `host` (a device id, Pen node id or unique
/// name) or `nodeId`; a bound remote machine drains itself and reports it to every hub (#4438).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MachineDrainArgs {
    #[serde(default)]
    pub node_id: Option<String>,
    #[serde(default)]
    pub host: Option<String>,
    pub client_request_id: String,
}

/// `machine.complete_drain` (`goat_machine_complete_drain`) arguments. Pass `host` (a device id, Pen node id or unique
/// name) or `nodeId`; a bound remote machine finishes draining itself and reports it to every hub (#4438).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MachineCompleteDrainArgs {
    #[serde(default)]
    pub node_id: Option<String>,
    #[serde(default)]
    pub host: Option<String>,
    pub client_request_id: String,
}

/// `machine.hide` / `machine.unhide` (`goat_machine_hide`, `goat_machine_unhide`) arguments: a bound
/// machine's device id (#4438).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MachineHideArgs {
    pub node_id: String,
    pub client_request_id: String,
}

/// `machine.decommission` (`goat_machine_decommission`, #4437) arguments: the machine (`host` or `nodeId`), the
/// decommission options, and `dryRun` (preview only), `confirm` (the machine's device id or name, required for a
/// real run) or `abort`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MachineDecommissionArgs {
    #[serde(default)]
    pub node_id: Option<String>,
    #[serde(default)]
    pub host: Option<String>,
    #[serde(default)]
    pub mode: goat2_contracts::MachineDecommissionMode,
    #[serde(default)]
    pub wait_timeout_secs: Option<u64>,
    #[serde(default)]
    pub wipe: goat2_contracts::MachineDecommissionWipe,
    #[serde(default)]
    pub uninstall: Option<bool>,
    #[serde(default)]
    pub leave_mesh: Option<bool>,
    #[serde(default)]
    pub forget_across_fleet: Option<bool>,
    #[serde(default)]
    pub power_off: goat2_contracts::MachineDecommissionPowerOff,
    #[serde(default)]
    pub dry_run: bool,
    #[serde(default)]
    pub confirm: Option<String>,
    #[serde(default)]
    pub abort: bool,
    pub client_request_id: String,
}

impl MachineDecommissionArgs {
    /// The decommission options these arguments name (defaults for what they leave out).
    #[must_use]
    pub fn options(&self) -> goat2_contracts::MachineDecommissionOptions {
        let d = goat2_contracts::MachineDecommissionOptions::default();
        goat2_contracts::MachineDecommissionOptions {
            mode: self.mode,
            wait_timeout_secs: self.wait_timeout_secs.unwrap_or(d.wait_timeout_secs),
            wipe: self.wipe,
            uninstall: self.uninstall.unwrap_or(d.uninstall),
            leave_mesh: self.leave_mesh.unwrap_or(d.leave_mesh),
            forget_across_fleet: self.forget_across_fleet.unwrap_or(d.forget_across_fleet),
            power_off: self.power_off,
        }
    }
}

/// `machine.decommission_status` (`goat_machine_decommission_status`, #4437) arguments: one machine (`host` or
/// `nodeId`), or every decommission this host keeps when both are left out.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MachineDecommissionStatusArgs {
    #[serde(default)]
    pub node_id: Option<String>,
    #[serde(default)]
    pub host: Option<String>,
}

/// `machine.placement` (`goat_machine_placement`) arguments.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MachinePlacementArgs {
    #[serde(default)]
    pub platform: Option<String>,
    #[serde(default)]
    pub provider_instance_id: Option<String>,
    #[serde(default)]
    pub driver: Option<String>,
    #[serde(default)]
    pub min_disk_bytes: Option<u64>,
    #[serde(default)]
    pub prefer_direct: Option<bool>,
}

/// `job.create`: a group for an outside client's launches.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct JobCreateArgs {
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<goat2_contracts::ProjectId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// The client's name for its agent. Display only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    pub client_request_id: String,
}

/// `job.list`: the calling client's own jobs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct JobListArgs {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<goat2_contracts::ExternalJobListState>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
}

/// `job.read`: one of the calling client's jobs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct JobReadArgs {
    pub job_id: goat2_contracts::ExternalJobId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completed_cursor: Option<String>,
}

/// `job.stop_running`: interrupt what runs in one of the calling client's jobs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct JobStopRunningArgs {
    pub job_id: goat2_contracts::ExternalJobId,
    pub client_request_id: String,
}
