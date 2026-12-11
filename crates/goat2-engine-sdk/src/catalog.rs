//! Skills and slash commands an engine's probe reports, shaped as GOAT 1's provider status carried
//! them (v1 `packages/contracts/src/server.ts:131-156` @ `916b5ccc1b2`: `ServerProviderSlashCommand`,
//! `ServerProviderSkill`). goat2-contracts has no probe fields for them yet, so
//! [PiFactory::probe_instance_with_catalog](crate::PiFactory::probe_instance_with_catalog) return them
//! beside the probe. Once `ProviderProbeResult` has `skills` / `slashCommands`, the factories'
//! `probe_instance_full` sets them from [ProbeCatalogUpdate::Listed].
use serde::{Deserialize, Serialize};

pub use goat2_contracts::{
    ServerProviderSlashCommand as ProviderSlashCommand,
    ServerProviderSlashCommandInput as SlashCommandInput,
};

/// v1 `ServerProviderSkill`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderSkill {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub short_description: Option<String>,
    /// Claude `disable-model-invocation`: only users can invoke.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_invocation_only: Option<bool>,
    /// Claude `user-invocable: false`: only agents can invoke.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_invocable: Option<bool>,
}

/// The lists one probe found.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProbeCatalog {
    pub skills: Vec<ProviderSkill>,
    pub slash_commands: Vec<ProviderSlashCommand>,
}

/// What one probe says about the lists (as goat2_engine_api::ProbeUsageUpdate does for usage).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProbeCatalogUpdate {
    /// The engine reported none (an error result, or no lists for this engine): keep what is shown.
    Unchanged,
    /// The machine lists, or the folder's when the probe named a folder.
    Listed(ProbeCatalog),
    /// The folder read failed (a message without secrets). Keep that folder's previous lists: v1
    /// failed the workspace snapshot instead of replacing it with an empty one (pi/status.ts:343).
    Failed(String),
}
