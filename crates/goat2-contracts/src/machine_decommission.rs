//! Wire contracts for the staged machine decommission workflow (`machine.decommission`, #4437):
//! drain -> wait for active runs -> remote uninstall/wipe -> Pen 2 leave -> fleet-wide forget -> power-off hook.
//!
//! The hub that runs a decommission keeps one [MachineDecommissionRecord] per machine (resumable, idempotent);
//! every stage carries its own receipt. Options are a closed input; records read from disk or another machine
//! ignore unknown fields so later stages or fields stay readable by older clients.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// What the `wait_runs` stage does when the machine still has active runs.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize, TS, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum MachineDecommissionMode {
    /// Wait (bounded by `waitTimeoutSecs`) until the machine's last run ends, then continue on its own.
    #[default]
    WaitForActiveRuns,
    /// Stop at `wait_runs` with `active_runs_remaining` while any run is active (resume later).
    FailIfBusy,
    /// Continue at once: the machine interrupts its own runs before it stops and wipes.
    InterruptAndStop,
}

/// Which local data the machine removes in the `uninstall_wipe` stage. Every category is off unless asked for.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize, TS, JsonSchema,
)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MachineDecommissionWipe {
    /// The machine's GOAT 2 data folder (threads, settings, its Pen node files). Needs `uninstall` and `leaveMesh`.
    #[serde(default)]
    pub goat_data: bool,
    /// GOAT-managed worktrees (`<data>/worktrees`).
    #[serde(default)]
    pub worktrees: bool,
    /// The provider sign-in files GOAT uses (`~/.codex/auth.json`, `~/.claude/.credentials.json`,
    /// `~/.config/gh/hosts.yml`). Never SSH keys.
    #[serde(default)]
    pub provider_auth: bool,
    /// GOAT 2 caches (`~/.cache/goat2`).
    #[serde(default)]
    pub caches: bool,
}

impl MachineDecommissionWipe {
    /// Whether any category is selected.
    #[must_use]
    pub fn any(&self) -> bool {
        self.goat_data || self.worktrees || self.provider_auth || self.caches
    }
}

/// Whether the hub powers the machine off after a clean teardown.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize, TS, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum MachineDecommissionPowerOff {
    /// Leave the machine (VM) running.
    #[default]
    None,
    /// Run the power-off hook configured for this machine on the hub (`<data>/decommission-hooks.json`).
    ProviderHook,
}

/// The options of one decommission. A resumed decommission must name the same options.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MachineDecommissionOptions {
    #[serde(default)]
    pub mode: MachineDecommissionMode,
    /// Upper bound of the `wait_for_active_runs` wait, in seconds (default 3600, at most 86400).
    #[serde(default = "default_wait_timeout_secs")]
    pub wait_timeout_secs: u64,
    #[serde(default)]
    pub wipe: MachineDecommissionWipe,
    /// Stop the machine's GOAT 2 host and remove its service unit (default true).
    #[serde(default = "default_true")]
    pub uninstall: bool,
    /// The machine leaves the Pen 2 mesh (default true); the hub revokes it when it does not.
    #[serde(default = "default_true")]
    pub leave_mesh: bool,
    /// Every hub of the fleet forgets the machine (default true).
    #[serde(default = "default_true")]
    pub forget_across_fleet: bool,
    #[serde(default)]
    pub power_off: MachineDecommissionPowerOff,
}

/// Default for [MachineDecommissionOptions::wait_timeout_secs].
pub const DEFAULT_DECOMMISSION_WAIT_SECS: u64 = 3600;
/// Upper bound for [MachineDecommissionOptions::wait_timeout_secs].
pub const MAX_DECOMMISSION_WAIT_SECS: u64 = 86_400;

fn default_wait_timeout_secs() -> u64 {
    DEFAULT_DECOMMISSION_WAIT_SECS
}

fn default_true() -> bool {
    true
}

impl Default for MachineDecommissionOptions {
    fn default() -> Self {
        Self {
            mode: MachineDecommissionMode::default(),
            wait_timeout_secs: DEFAULT_DECOMMISSION_WAIT_SECS,
            wipe: MachineDecommissionWipe::default(),
            uninstall: true,
            leave_mesh: true,
            forget_across_fleet: true,
            power_off: MachineDecommissionPowerOff::None,
        }
    }
}

/// The six stages, in the order they run.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, TS, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum MachineDecommissionStage {
    Drain,
    WaitRuns,
    UninstallWipe,
    PenLeave,
    FleetForget,
    PoweroffHook,
}

impl MachineDecommissionStage {
    /// Every stage in run order.
    pub const ALL: [Self; 6] = [
        Self::Drain,
        Self::WaitRuns,
        Self::UninstallWipe,
        Self::PenLeave,
        Self::FleetForget,
        Self::PoweroffHook,
    ];

    /// The wire name (`wait_runs`, ...).
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Drain => "drain",
            Self::WaitRuns => "wait_runs",
            Self::UninstallWipe => "uninstall_wipe",
            Self::PenLeave => "pen_leave",
            Self::FleetForget => "fleet_forget",
            Self::PoweroffHook => "poweroff_hook",
        }
    }
}

/// Where one stage is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MachineDecommissionStageStatus {
    /// Not reached yet (in a dry run: what would run).
    Pending,
    /// Running now.
    Running,
    /// `wait_runs` only: the machine still has active runs; the hub checks again on its own.
    Waiting,
    Done,
    /// Not asked for by the options.
    Skipped,
    /// Stopped here; `reason` says why. Calling `machine.decommission` again retries this stage.
    Failed,
}

/// One stage's receipt.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MachineDecommissionStageReceipt {
    pub stage: MachineDecommissionStage,
    pub status: MachineDecommissionStageStatus,
    /// A short human sentence about the stage's outcome or plan.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub detail: Option<String>,
    /// A stable machine-readable reason for `failed` (and some `done`/`waiting` outcomes).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub reason: Option<String>,
    #[serde(default)]
    pub attempts: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub started_at_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub finished_at_ms: Option<u64>,
    /// Stage-specific facts (the paths the machine will remove, the hubs that forgot it, the hook's argv, ...).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub data: Option<serde_json::Value>,
}

/// Where the whole decommission is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MachineDecommissionState {
    /// A dry run's preview: nothing ran and nothing was kept.
    Planned,
    Running,
    /// Waiting for the machine's last active run; the hub continues on its own.
    Waiting,
    Done,
    /// A stage failed; calling again resumes from it.
    Failed,
    /// Stopped by the person; the machine stays drained (`machine.uncordon` reverses that).
    Aborted,
}

impl MachineDecommissionState {
    /// Whether no stage runs any more without a new call.
    #[must_use]
    pub fn is_settled(self) -> bool {
        matches!(
            self,
            Self::Planned | Self::Done | Self::Failed | Self::Aborted
        )
    }
}

/// One machine's decommission, as the hub that runs it keeps it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MachineDecommissionRecord {
    /// The machine's device id.
    pub node_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub name: Option<String>,
    /// The Pen node the machine was bound to when the decommission started (for the leave check and revoke).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub pen_node_id: Option<String>,
    pub options: MachineDecommissionOptions,
    pub state: MachineDecommissionState,
    /// One receipt per stage, in run order.
    pub stages: Vec<MachineDecommissionStageReceipt>,
    #[serde(default)]
    pub dry_run: bool,
    /// The plan retires the machine (uninstall, leave the mesh or forget it), so before the machine is torn down or
    /// leaves, the hub detaches its OpenCodex Child link (when this hub attached it) and revokes the OpenCodex Home links
    /// GOAT recorded for it. Absent on a record written before that step existed: such a record never runs it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub opencodex_cleanup: Option<bool>,
    /// The machine's active runs at the last check.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub active_runs: Option<u32>,
    /// When `wait_runs` gives up (`wait_for_active_runs`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub wait_deadline_ms: Option<u64>,
    pub created_at_ms: u64,
    pub updated_at_ms: u64,
}

impl MachineDecommissionRecord {
    /// The receipt of `stage`.
    #[must_use]
    pub fn stage(
        &self,
        stage: MachineDecommissionStage,
    ) -> Option<&MachineDecommissionStageReceipt> {
        self.stages.iter().find(|s| s.stage == stage)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn options_default_to_a_safe_plan_and_reject_unknown_fields() {
        let o: MachineDecommissionOptions = serde_json::from_str("{}").unwrap();
        assert_eq!(o, MachineDecommissionOptions::default());
        assert!(!o.wipe.any(), "nothing is wiped unless asked for");
        assert!(o.uninstall && o.leave_mesh && o.forget_across_fleet);
        assert_eq!(o.power_off, MachineDecommissionPowerOff::None);
        assert!(
            serde_json::from_str::<MachineDecommissionOptions>(r#"{"wipe":{"ssh":true}}"#).is_err()
        );
        let o: MachineDecommissionOptions = serde_json::from_value(serde_json::json!({
            "mode": "interrupt_and_stop", "wipe": {"goatData": true}, "powerOff": "provider_hook"
        }))
        .unwrap();
        assert_eq!(o.mode, MachineDecommissionMode::InterruptAndStop);
        assert!(o.wipe.goat_data && o.wipe.any());
    }

    #[test]
    fn records_ignore_unknown_fields_from_newer_hubs() {
        let rec: MachineDecommissionRecord = serde_json::from_value(serde_json::json!({
            "nodeId": "cc-11", "options": {}, "state": "waiting", "createdAtMs": 1, "updatedAtMs": 2,
            "stages": [{"stage": "wait_runs", "status": "waiting", "attempts": 1, "later": 1}],
            "later": true
        }))
        .unwrap();
        assert_eq!(rec.state, MachineDecommissionState::Waiting);
        assert_eq!(
            rec.stage(MachineDecommissionStage::WaitRuns)
                .unwrap()
                .status,
            MachineDecommissionStageStatus::Waiting
        );
    }
}
