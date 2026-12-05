//! Wire contracts for this machine's owner name and machine name (PRD part10 identity.md "세 가지 이름", "첫 실행",
//! "화면: 계정은 왼쪽 아래"): "identity_read" answers what first run and the account menu show, "identity_set" signs
//! a new owner name (Pen's mesh-wide "owner" record) and renames this machine (Pen's "name" record). Local UI only.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// How this machine reaches its other machines today. Signing in needs the GOAT cloud service, which is not
/// running yet, so every host answers "anonymous" until a Pen account binding exists.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum IdentityAccountMode {
    /// No GOAT account: machines reach each other over Tailscale only (owner decision 2026-11-29).
    Anonymous,
    /// The mesh is bound to a GOAT account.
    Account,
}

/// Tailscale on this machine, as "tailscale status --json" says.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TailscaleState {
    Running,
    /// Installed but not connected (or it gave no readable answer).
    Stopped,
    /// Not installed here.
    Missing,
}

/// Why a machine name is likely the same on several machines.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SharedNameReason {
    /// A hostname images give every machine made from them (Cursor Cloud's "cursor", "ubuntu", a container id).
    ImageHostname,
    /// Another device on this tailnet has the same name.
    TailnetDuplicate,
}

/// Result of "identity_read" and "identity_set".
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MachineIdentity {
    /// The mesh owner's name from Pen's signed owner record; absent until someone sets one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional = nullable)]
    #[schemars(length(min = 1, max = 64))]
    pub owner_name: Option<String>,
    /// This machine's Pen name; absent when Pen is not running here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional = nullable)]
    #[schemars(length(min = 1, max = 32))]
    pub machine_name: Option<String>,
    /// What to put in an empty owner-name field: the Tailscale user's display name, else the OS account's name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional = nullable)]
    #[schemars(length(min = 1, max = 64))]
    pub suggested_owner_name: Option<String>,
    /// A better machine name than "machineName" when that one is likely shared (from the computer's own label).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional = nullable)]
    #[schemars(length(min = 1, max = 32))]
    pub suggested_machine_name: Option<String>,
    /// Set when "machineName" is likely the same on several machines: first run asks a person to confirm or change it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional = nullable)]
    pub shared_name: Option<SharedNameReason>,
    pub account: IdentityAccountMode,
    pub tailscale: TailscaleState,
    /// Machines in this mesh, this one included (0 when Pen is not running).
    pub machines: u32,
    /// True until a person confirmed the owner name and this machine's name on this machine.
    pub needs_confirmation: bool,
}
