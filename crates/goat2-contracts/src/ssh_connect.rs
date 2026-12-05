//! Wire contracts for connecting a machine over SSH (`ssh_hosts_list`, `ssh_connect`, `ssh_forget`).
//!
//! GOAT 1 parity (`~/Developer/goat` @ 916b5ccc1b2): the host list of `packages/ssh/src/config.ts:364-443`, the
//! add flow of `apps/server/src/sshRemote/SshDeviceAdd.ts:60-110` (outcomes failed / needs review / connected) and the
//! host-key review of `packages/ssh/src/hostKey.ts:74-134` with its opaque review id
//! (`packages/contracts/src/sshHost.ts:283-286`). Only the person sees a fingerprint: the MCP and CLI surfaces that
//! act for an agent never pass on `hostKey` or `trustToken` (v1 `SshDeviceAdd.ts:125-129`).
//!
//! Receipts: every `ssh_connect` (the first check and each approval) carries a fresh `clientRequestId`; a repeat
//! of one id replays that call's result. `ssh_hosts_list` is never replayed: a repeat reads the files again.

use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize};
use ts_rs::TS;

use crate::MachineRef;

/// Longest target (alias or address) a frame carries.
pub const MAX_SSH_TARGET_CHARS: usize = 256;
/// Longest SSH user name a frame carries.
pub const MAX_SSH_USER_CHARS: usize = 64;
/// Trust token length bounds (the host mints 32 lower-case hex characters).
pub const MIN_SSH_TRUST_TOKEN_CHARS: usize = 16;
pub const MAX_SSH_TRUST_TOKEN_CHARS: usize = 128;

fn bad<E: serde::de::Error>(what: &str) -> E {
    E::custom(format!("invalid {what}"))
}

fn printable(s: &str) -> bool {
    !s.chars().any(char::is_control)
}

fn bounded<'de, D: Deserializer<'de>>(d: D, what: &str, max: usize) -> Result<String, D::Error> {
    let s = String::deserialize(d)?;
    let n = s.chars().count();
    if n == 0 || n > max || !printable(&s) {
        return Err(bad(what));
    }
    Ok(s)
}

/// `ssh_connect.target` / `ssh_forget.alias`: 1..=256 characters, no control character.
pub(crate) fn ssh_target<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    bounded(d, "ssh target", MAX_SSH_TARGET_CHARS)
}

/// `ssh_connect.user`: absent, or 1..=64 characters without control characters.
pub(crate) fn ssh_user_opt<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    bounded(d, "ssh user", MAX_SSH_USER_CHARS).map(Some)
}

/// `ssh_connect.port`: absent, or 1..=65535.
pub(crate) fn ssh_port_opt<'de, D: Deserializer<'de>>(d: D) -> Result<Option<u16>, D::Error> {
    match u16::deserialize(d)? {
        0 => Err(bad("ssh port")),
        p => Ok(Some(p)),
    }
}

/// `ssh_connect.trustToken`: absent, or 16..=128 of `[A-Za-z0-9_-]`.
pub(crate) fn ssh_trust_token_opt<'de, D: Deserializer<'de>>(
    d: D,
) -> Result<Option<String>, D::Error> {
    let s = String::deserialize(d)?;
    let ok = (MIN_SSH_TRUST_TOKEN_CHARS..=MAX_SSH_TRUST_TOKEN_CHARS).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
    if ok {
        Ok(Some(s))
    } else {
        Err(bad("trust token"))
    }
}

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
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SshHostEntry {
    /// What `ssh_connect.target` takes for this host: the alias, or for a known_hosts entry its name with any
    /// non-default port (`host:2222`, `[v6]:2222`), so two ports of one host stay two entries.
    pub target: String,
    pub source: SshHostSource,
}

/// Result of `ssh_hosts_list`: sorted by target, one entry per target.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SshHostList {
    pub hosts: Vec<SshHostEntry>,
}

/// How an `ssh_connect` ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SshConnectOutcome {
    /// GOAT runs on the machine and the machine joined this fleet (`machine` names it).
    Connected,
    /// The host presented a key nobody approved yet (`hostKey`, `trustToken`): a person checks the fingerprint
    /// and connects again with `trustToken`.
    NeedsTrust,
    /// `failure` says why.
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
    /// The host key could not be read, or the approval no longer matches what was reviewed (another key, another
    /// endpoint, an expired or used trust token).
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
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SshHostKey {
    pub fingerprint: String,
    pub algorithm: String,
}

/// Result of `ssh_connect`. Closed, absent-only optional members; decoding refuses a result whose members do not
/// fit its outcome (needs_trust carries `hostKey` and `trustToken` and nothing else does; connected carries
/// `machine`; failed carries `failure`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(
    rename_all = "camelCase",
    deny_unknown_fields,
    try_from = "SshConnectResultWire"
)]
#[schemars(with = "SshConnectResultWire")]
pub struct SshConnectResult {
    /// The target as asked (alias or address).
    pub target: String,
    /// The ssh alias GOAT uses for the host from now on: the config alias, or the alias it made for an address.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub alias: Option<String>,
    pub outcome: SshConnectOutcome,
    pub step: SshConnectStep,
    /// The key to review (`needs_trust` only). Never on an agent's result.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub host_key: Option<SshHostKey>,
    /// Single-use review id the host bound to this endpoint and key (`needs_trust` only); it expires after ten
    /// minutes. Never on an agent's result.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub trust_token: Option<String>,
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
    /// The machine that joined (`connected` only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub machine: Option<MachineRef>,
    /// The install run on the host: OS, architecture, GOAT version and provider CLIs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub prepare: Option<crate::SshHostPrepareResult>,
}

/// The wire form [SshConnectResult] decodes through (absent-only members, closed).
#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[schemars(rename = "SshConnectResult")]
#[schemars(extend("allOf" = [
    {
        "if": {"properties": {"outcome": {"const": "needs_trust"}}},
        "then": {"required": ["hostKey", "trustToken"], "not": {"anyOf": [{"required": ["failure"]}, {"required": ["machine"]}]}}
    },
    {
        "if": {"properties": {"outcome": {"const": "connected"}}},
        "then": {"required": ["machine"], "not": {"anyOf": [{"required": ["failure"]}, {"required": ["hostKey"]}, {"required": ["trustToken"]}]}}
    },
    {
        "if": {"properties": {"outcome": {"const": "failed"}}},
        "then": {"required": ["failure"], "not": {"anyOf": [{"required": ["machine"]}, {"required": ["hostKey"]}, {"required": ["trustToken"]}]}}
    }
]))]
struct SshConnectResultWire {
    target: String,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
    #[schemars(with = "String")]
    alias: Option<String>,
    outcome: SshConnectOutcome,
    step: SshConnectStep,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
    #[schemars(with = "SshHostKey")]
    host_key: Option<SshHostKey>,
    #[serde(default, deserialize_with = "ssh_trust_token_opt")]
    #[schemars(
        with = "String",
        length(min = 16, max = 128),
        regex(pattern = r"^[A-Za-z0-9_-]+$")
    )]
    trust_token: Option<String>,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
    #[schemars(with = "SshConnectFailure")]
    failure: Option<SshConnectFailure>,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
    #[schemars(with = "String")]
    message: Option<String>,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
    #[schemars(with = "String")]
    fix: Option<String>,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
    #[schemars(with = "MachineRef")]
    machine: Option<MachineRef>,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
    #[schemars(with = "crate::SshHostPrepareResult")]
    prepare: Option<crate::SshHostPrepareResult>,
}

impl TryFrom<SshConnectResultWire> for SshConnectResult {
    type Error = &'static str;
    fn try_from(w: SshConnectResultWire) -> Result<Self, Self::Error> {
        let review = w.host_key.is_some() || w.trust_token.is_some();
        let fits = match w.outcome {
            SshConnectOutcome::NeedsTrust => {
                w.host_key.is_some()
                    && w.trust_token.is_some()
                    && w.failure.is_none()
                    && w.machine.is_none()
            }
            SshConnectOutcome::Connected => w.machine.is_some() && w.failure.is_none() && !review,
            SshConnectOutcome::Failed => w.failure.is_some() && w.machine.is_none() && !review,
        };
        if !fits {
            return Err("ssh_connect result members do not fit its outcome");
        }
        Ok(Self {
            target: w.target,
            alias: w.alias,
            outcome: w.outcome,
            step: w.step,
            host_key: w.host_key,
            trust_token: w.trust_token,
            failure: w.failure,
            message: w.message,
            fix: w.fix,
            machine: w.machine,
            prepare: w.prepare,
        })
    }
}

/// Result of `ssh_forget`: whether GOAT removed its alias and pinned key for the host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SshForgetResult {
    pub alias: String,
    pub removed: bool,
}
