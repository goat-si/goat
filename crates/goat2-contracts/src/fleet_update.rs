//! Wire contracts for SSH host auto-bootstrap (`ssh_host_prepare`) and fleet-wide auto-updater
//! (`fleet_update_check`, `fleet_update_apply`, `opencodex_sync`).

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// High-level status of an `ssh_host_prepare` run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SshHostPrepareStatus {
    Ready,
    Failed,
    Installing,
}

/// Lifecycle stage reached by an `ssh_host_prepare` run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SshHostPrepareStage {
    Validate,
    Probe,
    Transfer,
    Verify,
    Install,
    ServiceStart,
    HealthWait,
    ProviderDiagnosis,
    Complete,
}

/// Readiness probe summary for one provider CLI on a prepared host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProviderCliDiagnosis {
    pub provider: String,
    pub installed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub path: Option<String>,
    pub healthy: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub detail: Option<String>,
}

/// Structured result returned by `ssh_host_prepare` / `ssh.host_prepare`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SshHostPrepareResult {
    pub host: String,
    pub status: SshHostPrepareStatus,
    pub stage: SshHostPrepareStage,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub os: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub arch: Option<String>,
    pub server_healthy: bool,
    pub providers_diagnosed: Vec<ProviderCliDiagnosis>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub error: Option<String>,
}

/// Whether a server entry represents the local desktop app or a `goat2-host` server.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FleetServerKind {
    DesktopApp,
    HostServer,
}

/// One row in `fleet_update_check.appAndServers`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FleetServerUpdateEntry {
    pub id: String,
    pub host: String,
    pub machine_label: String,
    pub platform: String,
    pub is_local: bool,
    pub kind: FleetServerKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub current_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub available_version: Option<String>,
    pub update_available: bool,
    pub selectable: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub reason: Option<String>,
}

/// Runtime category inside `fleet_update_check.runtimes`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FleetRuntimeKind {
    ProviderCli,
    Opencodex,
}

/// OpenCodex topology role for a machine (Home must always update before Children).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum OpenCodexRole {
    Home,
    Child,
}

/// One row in `fleet_update_check.runtimes`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FleetRuntimeUpdateEntry {
    pub id: String,
    pub host: String,
    pub machine_label: String,
    pub runtime: String,
    pub kind: FleetRuntimeKind,
    pub open_codex_role: Option<OpenCodexRole>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub current_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub available_version: Option<String>,
    pub update_available: bool,
    pub selectable: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub reason: Option<String>,
}

/// Per-host error observed while probing the fleet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FleetHostError {
    pub host: String,
    pub error: String,
}

/// Result of `fleet_update_check`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FleetUpdateCheckResult {
    pub checked_at: String,
    pub checking_more: bool,
    pub app_and_servers: Vec<FleetServerUpdateEntry>,
    pub runtimes: Vec<FleetRuntimeUpdateEntry>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub timed_out_hosts: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub errors: Vec<FleetHostError>,
    /// Each machine's automatic updates as its host last published them (this machine as
    /// `local`); omitted by hosts before automatic updates.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub auto_update: Vec<FleetMachineAutoUpdate>,
}

/// What a machine's automatic updates did last (GOAT 1 kept a last-replacement record per
/// runtime, apps/server/src/cli/sshHelper.ts `SSH_REPLACEMENT_RECORD_FILE` @ origin/dev).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FleetAutoUpdateOutcome {
    /// Both switches are off.
    Off,
    /// Nothing to update.
    UpToDate,
    /// An update is due but waits (running threads, backoff, or its Home).
    Waiting,
    /// This machine's GOAT 2 server replacement was started and is not confirmed yet.
    Updating,
    Updated,
    Failed,
}

/// One machine's automatic updates: its switches and its last result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FleetAutoUpdateState {
    /// Provider CLIs and OpenCodex update on their own.
    pub runtimes: bool,
    /// The GOAT 2 server updates on its own, on this build's release channel.
    pub servers: bool,
    /// The OpenCodex Home whose switches this Child follows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub follows_home: Option<String>,
    pub outcome: FleetAutoUpdateOutcome,
    /// What happened, in words people read (`Codex 0.172.0 → 0.174.0`, `2 threads running`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub detail: Option<String>,
    /// When the outcome was recorded (RFC 3339).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub at: Option<String>,
    /// When the next attempt may run (RFC 3339), while waiting or backing off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub next_attempt_at: Option<String>,
}

/// [FleetAutoUpdateState] of one fleet machine, keyed like the check's rows (`host`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FleetMachineAutoUpdate {
    pub host: String,
    pub state: FleetAutoUpdateState,
}

/// Outcome of applying a single server or runtime update in `fleet_update_apply`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FleetApplyItemStatus {
    Updated,
    AlreadyCurrent,
    Skipped,
    Failed,
}

/// Per-item execution record in `fleet_update_apply`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FleetApplyItemResult {
    pub id: String,
    pub host: String,
    pub target: String,
    pub status: FleetApplyItemStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub from_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub to_version: Option<String>,
    pub open_codex_role: Option<OpenCodexRole>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub error: Option<String>,
}

/// Result of `fleet_update_apply`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FleetUpdateApplyResult {
    pub open_codex_order_enforced: bool,
    pub servers: Vec<FleetApplyItemResult>,
    pub runtimes: Vec<FleetApplyItemResult>,
    pub succeeded: u32,
    pub failed: u32,
    pub skipped: u32,
}

/// Per-host failure entry returned by `opencodex_sync`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct OpenCodexHostSyncFailure {
    pub host: String,
    pub role: Option<OpenCodexRole>,
    pub error: String,
}

/// Result of `opencodex_sync`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct OpenCodexSyncResult {
    pub home_host: Option<String>,
    pub synced_hosts: Vec<String>,
    pub failed_hosts: Vec<OpenCodexHostSyncFailure>,
    pub models_loaded: u32,
}
