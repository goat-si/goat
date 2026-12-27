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

/// How a prepared host is kept running when it is not the platform service (#5900).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SshHostServiceMode {
    /// No systemd user manager on the Linux host: the installer's keepalive loop started the host and restarts it
    /// while the machine runs, but nothing starts it again after a reboot.
    Keepalive,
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
    /// Set when the host runs under the installer's keepalive instead of a platform service (#5900).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub service_mode: Option<SshHostServiceMode>,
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
    /// This row is the fleet's Pen Hub (GOAT 1's Home server), shown on a machine that reads the fleet through it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub is_home: bool,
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
    /// Set when the update moves this runtime off a renamed npm package (#4751): the package it
    /// leaves (`@mariozechner/pi-coding-agent`); the dialog offers "Migrate & update".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub migrate_from: Option<String>,
}

/// Per-host error observed while probing the fleet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FleetHostError {
    pub host: String,
    pub error: String,
    /// Why, when the host knows (#4264): clients word it in the person's language and keep
    /// `error` (English, with the details) as the fallback. Absent from hosts before it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub reason: Option<FleetHostErrorReason>,
}

crate::open_enum! {
    /// Why a machine's update check said what it said (#4264).
    pub enum FleetHostErrorReason => FleetHostErrorReasonKnown {
        /// The machine's GOAT 2 is older than the update report over Pen, and the check could not reach it another
        /// way: update GOAT 2 on that machine itself.
        HostTooOld => "host_too_old",
        /// The machine is linked through the Pen relay and did not answer the update check in time; the relay may be
        /// slow. Checking again usually works.
        RelaySlow => "relay_slow",
        /// The machine did not answer the update check in time.
        NoAnswer => "no_answer",
        /// The machine answered with what it already knows and is still checking its runtimes; they follow.
        StillChecking => "still_checking",
        /// The machine could not be reached over Pen.
        Unreachable => "unreachable",
        /// The machine has updates that cannot be applied from this machine (a Windows machine, or one this
        /// machine cannot reach over SSH): update them on that machine.
        UpdateOnMachine => "update_on_machine",
        /// This machine reads the rest of the fleet through its Pen Hub, and the Hub could not be reached or did not
        /// answer in time: only this machine is shown. Checking again usually works.
        HubUnreachable => "hub_unreachable",
        /// This machine reads the rest of the fleet through its Pen Hub, and the Hub runs an older GOAT 2 that cannot
        /// share it: only this machine is shown until GOAT 2 on the Hub is updated.
        HubTooOld => "hub_too_old",
    }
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
    /// Updates left to the person because no retry can fix them (a runtime that needs a sign-in there,
    /// a folder this user cannot write), with what to do (`OpenCode: sign in there first`). They are
    /// not failures of the round: [Self::outcome] comes from the other updates.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub needs_person: Option<String>,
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
    /// Set when the item was not run because threads were working on its machine (or that could not
    /// be read) and the apply was not forced (#4750): `Force update now` runs it anyway.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub waiting: Option<FleetApplyWaiting>,
}

crate::open_enum! {
    /// Why an update item waited instead of running (#4750).
    pub enum FleetApplyWaitReason => FleetApplyWaitReasonKnown {
        /// Threads are working on that machine.
        Busy => "busy",
        /// Whether threads are working there could not be read (no live host status, e.g. an SSH-only
        /// machine), which counts as busy.
        ActivityUnknown => "activity_unknown",
    }
}

/// An update item that waited for its machine to be idle (#4750).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FleetApplyWaiting {
    pub reason: FleetApplyWaitReason,
    /// Threads working there, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub busy_threads: Option<u32>,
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
    /// Set when the Child refused a sync bound to another link (OpenCodex `ocx sync --expect-link`, exit 5):
    /// nothing was changed on that machine. Absent for every other failure and from hosts before P1-03.1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub link_mismatch: Option<OpenCodexLinkMismatchReason>,
}

/// Result of `opencodex_sync`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct OpenCodexSyncResult {
    pub home_host: Option<String>,
    pub synced_hosts: Vec<String>,
    pub failed_hosts: Vec<OpenCodexHostSyncFailure>,
    pub models_loaded: u32,
    /// Children not synced this time, with nothing changed on them (P1-03.1): a sync restarts the Child's OpenCodex
    /// runtime and ends the turns it relays, so it runs only while that machine's GOAT host holds all its work.
    /// Empty from hosts before P1-03.1.
    #[serde(default)]
    pub deferred_hosts: Vec<OpenCodexHostSyncDeferral>,
    /// Children whose sync was sent but whose outcome never came back (timeout or lost stream): it may have run.
    /// Never retried automatically; the next `opencodex_sync` reads the machine again. Empty from hosts before
    /// P1-03.1.
    #[serde(default)]
    pub unknown_hosts: Vec<OpenCodexHostSyncUnknown>,
}

crate::open_enum! {
    /// Why OpenCodex refused a link-bound Child sync: the `reason` of the last stderr line
    /// `{"phase":"child_link_mismatch","reason":R}` of `ocx sync --expect-link <linkId>` (exit 5; lidge-jun/opencodex
    /// `src/client/sync-expectation.ts`). A reason this build does not know is `other`; OpenCodex's text never
    /// travels.
    pub enum OpenCodexLinkMismatchReason => OpenCodexLinkMismatchReasonKnown {
        Disconnected => "disconnected",
        InvalidState => "invalid_state",
        DisconnectPending => "disconnect_pending",
        PendingOperation => "pending_operation",
        HubClient => "hub_client",
        LinkClient => "link_client",
        OtherLink => "other_link",
        OtherKey => "other_key",
        ClientInitiatedLink => "client_initiated_link",
        Other => "other",
    }
}

crate::open_enum! {
    /// Why a Child was not synced this time; nothing changed on it.
    pub enum OpenCodexSyncDeferral => OpenCodexSyncDeferralKnown {
        /// Threads work on that machine (a run, queued input, a live subagent, or a run waiting for the person).
        Busy => "busy",
        /// That machine's activity could not be read, which counts as busy.
        ActivityUnknown => "activity_unknown",
        /// The Home has no OpenCodex link to that machine, or more than one.
        NoLink => "no_link",
        /// That machine is reached only over SSH: no GOAT host there can hold its work during the sync. Sync it by
        /// hand while nothing works there (it ends any running turn).
        NotFenced => "not_fenced",
        /// That machine's GOAT 2 host does not offer the fenced sync yet: update it first.
        ChildTooOld => "child_too_old",
        /// That machine's OpenCodex cannot bind a sync to its link (`ocx sync --expect-link`, OpenCodex 2.93.0 and
        /// later): update OpenCodex there first. GOAT never falls back to an unbound sync.
        OpencodexTooOld => "opencodex_too_old",
    }
}

crate::open_enum! {
    /// Why the outcome of a sent Child sync is unknown.
    pub enum OpenCodexSyncUnknownCause => OpenCodexSyncUnknownCauseKnown {
        /// No answer within the deadline; the sync may still run or have run.
        TimedOut => "timed_out",
        /// The Pen stream ended before the answer.
        StreamLost => "stream_lost",
    }
}

/// A Child `opencodex_sync` did not sync this time.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct OpenCodexHostSyncDeferral {
    pub host: String,
    pub reason: OpenCodexSyncDeferral,
    /// Threads working there, when `reason` is `busy` and the count is known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub busy_threads: Option<u32>,
}

/// A Child whose sync outcome is unknown.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct OpenCodexHostSyncUnknown {
    pub host: String,
    pub cause: OpenCodexSyncUnknownCause,
}

/// What a Child's GOAT host answers to the Home's fenced sync request (mesh RPC `opencodex_child_sync`). The Child
/// closes admission of new work and checks that none runs, then runs `ocx sync --json --expect-link <linkId>` and keeps
/// admission closed until OpenCodex is done (including its own runtime restart).
///
/// The Home counts an answer it cannot decode (an outcome a newer Child added) and any transport loss after the
/// request was sent as `unknown`: the sync may have run. `unknown` is never retried automatically.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(
    tag = "outcome",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum OpenCodexChildSyncOutcome {
    Synced {
        models_loaded: u32,
    },
    Deferred {
        reason: OpenCodexSyncDeferral,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        busy_threads: Option<u32>,
    },
    LinkMismatch {
        reason: OpenCodexLinkMismatchReason,
    },
    /// `ocx sync` ran past its deadline on the Child: it may have changed the machine. Never retried automatically;
    /// the next `opencodex_sync` reads the machine again.
    Unknown {
        cause: OpenCodexSyncUnknownCause,
    },
    /// `ocx sync` failed for another reason; `error` is one redacted line, at most 2048 characters (the Home cuts a
    /// longer one). OpenCodex can fail after applying part of a sync (its restart or journal hand-over failed), so a
    /// failure never means "nothing changed"; running `opencodex_sync` again is safe.
    Failed {
        error: String,
    },
}
