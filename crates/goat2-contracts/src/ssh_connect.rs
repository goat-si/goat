//! Wire contracts for connecting a machine over SSH (`ssh_hosts_list`, `ssh_connect`, `ssh_forget`).
//!
//! GOAT 1 parity (`~/Developer/goat` @ 916b5ccc1b2): the alias list of `packages/ssh/src/config.ts:364-443`, the
//! add flow of `apps/server/src/sshRemote/SshDeviceAdd.ts:60-110` (outcomes failed / needs review / connected) and the
//! host-key review of `packages/ssh/src/hostKey.ts:74-134`. Only the person sees a fingerprint: the MCP and CLI
//! surfaces that act for an agent drop [SshConnectResult::host_key] (v1 `SshDeviceAdd.ts:125-129`).

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::MachineRef;

/// Where an SSH host name came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SshHostSource {
    /// A literal `Host` name in `~/.ssh/config` or a file it includes.
    SshConfig,
    /// A Pen alias (`goat2-pen-<name>`) from Pen's own ssh config, pinned by Pen.
    Pen,
    /// An alias GOAT made for a typed address after the person approved its host key
    /// (`~/.ssh/goat2-hosts/<alias>.conf`).
    Goat,
    /// A host in `~/.ssh/known_hosts` that no config names.
    KnownHosts,
}

/// One host a person can pick in Add a machine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SshHostEntry {
    pub alias: String,
    pub source: SshHostSource,
}

/// Result of `ssh_hosts_list`: sorted by alias, one entry per alias.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SshHostList {
    pub hosts: Vec<SshHostEntry>,
}

/// How an `ssh_connect` ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SshConnectOutcome {
    /// GOAT runs on the machine and the machine joined this fleet.
    Connected,
    /// The host presented a key nobody approved yet: a person checks the fingerprint and connects again with
    /// `trustFingerprint`.
    NeedsTrust,
    Failed,
}

/// The step an `ssh_connect` reached (v1 preflight rows, `SshPreflightChecklist.tsx:22-38`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SshConnectStep {
    Address,
    Reachability,
    HostKey,
    SignIn,
    Install,
    Join,
    Done,
}

/// Why an `ssh_connect` failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SshConnectFailure {
    /// The address or user/port did not parse.
    InvalidTarget,
    /// No answer from the host (name, network, port or sshd).
    Unreachable,
    /// The host presented a different key than the one known or approved. GOAT never replaces a key; Forget the
    /// host and add it again to review the new one.
    HostKeyChanged,
    /// The host key could not be read or did not match what the person approved.
    HostKeyUnverified,
    /// The host refused this computer's SSH key (GOAT signs in with keys or ssh-agent only).
    AuthFailed,
    /// `~/.ssh/config` overrides what GOAT pinned, or a file GOAT would write is not a plain file.
    SshConfigConflict,
    /// This machine's Pen is not running, so GOAT cannot invite the host into the fleet.
    PenUnavailable,
    /// Installing or starting GOAT on the host failed (see `prepare`).
    InstallFailed,
    /// GOAT started on the host but it did not join this fleet in time.
    JoinTimedOut,
}

/// A host key for the person to review: `SHA256:<base64>` and the key algorithm (v1 `hostKey.ts:104-134`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SshHostKey {
    pub fingerprint: String,
    pub algorithm: String,
}

/// Result of `ssh_connect`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SshConnectResult {
    /// The target as asked (alias or address).
    pub target: String,
    /// The ssh alias GOAT uses for the host from now on: the config alias, or the alias it made for an address.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub alias: Option<String>,
    pub outcome: SshConnectOutcome,
    pub step: SshConnectStep,
    /// The key to review (`needs_trust`). Never on an agent's result.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub host_key: Option<SshHostKey>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub failure: Option<SshConnectFailure>,
    /// One plain sentence for the person.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub message: Option<String>,
    /// A command the person can run to fix it (for example `ssh-copy-id`), never holding a secret.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub fix: Option<String>,
    /// The machine that joined (`connected`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub machine: Option<MachineRef>,
    /// The install run on the host: OS, architecture, GOAT version and provider CLIs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub prepare: Option<crate::SshHostPrepareResult>,
}

/// Result of `ssh_forget`: whether GOAT removed its alias and pinned key for the host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SshForgetResult {
    pub alias: String,
    pub removed: bool,
}
