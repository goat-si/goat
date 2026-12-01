//! Provider probe results: what the host knows about an installed provider without a session.
//!
//! Lifted from GOAT v1 (goat origin/dev 916b5ccc): `packages/contracts/src/server.ts`
//! (`ServerProvider` subset, `ServerProviderAuth`, `ServerProviderModel`),
//! `serverProviderState.ts` and `model.ts` (`ModelCapabilities`, `ProviderOptionDescriptor`).

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// v1 `ServerProviderState`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ServerProviderState {
    Ready,
    Warning,
    Error,
    Disabled,
}

/// v1 `ServerProviderAuthStatus`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ServerProviderAuthStatus {
    Authenticated,
    Unauthenticated,
    Unknown,
}

/// v1 `ServerProviderCli`: whether the probe found the provider's CLI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ServerProviderCli {
    Present,
    Missing,
    None,
}

/// v1 `AcpRegistryUrlAuthAction` (`acpRegistry.ts`): the sign-in URL an ACP registry agent asked the
/// person to open, answered by its elicitation id.
///
/// `url` is a v1 `SignInUrl` (trimmed, http(s) only, at most 16384 characters), checked by serde
/// and the schema alike because clients open it. v1's length checks on the other strings are not
/// carried: the registry driver bounds what it reads, and serde and the schema accept the same values.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AcpRegistryUrlAuthAction {
    pub elicitation_id: String,
    #[serde(with = "crate::serde_util::sign_in_url")]
    #[ts(as = "String")]
    #[schemars(
        with = "String",
        length(min = 1, max = 16384),
        regex(
            pattern = r"^[Hh][Tt][Tt][Pp][Ss]?://(?:[\s\S]*[^\t\n\v\f\r \u00a0\u1680\u2000-\u200a\u2028\u2029\u202f\u205f\u3000\ufeff])?$"
        )
    )]
    pub url: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub created_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub expires_at: Option<String>,
}

/// v1 `ServerProviderAuth`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ServerProviderAuth {
    pub status: ServerProviderAuthStatus,
    #[serde(rename = "type", default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub auth_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub email: Option<String>,
    /// Pending ACP registry sign-in (v1 `action`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub action: Option<AcpRegistryUrlAuthAction>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub can_logout: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub subscription_sharing: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub profile_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub workspace_id: Option<String>,
    /// Origin of the custom endpoint the instance sends its requests to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub endpoint: Option<String>,
}

/// v1 `ProviderOptionChoice`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProviderOptionChoice {
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub is_default: Option<bool>,
}

/// v1 select option `role`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ProviderOptionRole {
    Reasoning,
}

/// v1 `ProviderOptionDescriptor` (`select` or `boolean`), e.g. reasoning effort.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum ProviderOptionDescriptor {
    Select {
        id: String,
        label: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        description: Option<String>,
        options: Vec<ProviderOptionChoice>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        current_value: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        prompt_injected_values: Option<Vec<String>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        role: Option<ProviderOptionRole>,
    },
    Boolean {
        id: String,
        label: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        description: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        current_value: Option<bool>,
    },
}

/// v1 `ModelCapabilities`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ModelCapabilities {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub option_descriptors: Option<Vec<ProviderOptionDescriptor>>,
}

/// v1 model `badge`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ModelBadge {
    New,
}

/// v1 `ServerProviderModel`: one model the provider offers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ServerProviderModel {
    pub slug: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub short_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub sub_provider: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub aliases: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub badge: Option<ModelBadge>,
    pub is_custom: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub is_default: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub is_legacy: Option<bool>,
    /// False when sessions can use the model but application text generation cannot.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub supports_text_generation: Option<bool>,
    pub capabilities: Option<ModelCapabilities>,
}

/// v1 server.ts:131-173. Skill paths identify local files; do not expose them through phone APIs.
/// Producers drop entries with blank or over-limit names or paths, cut descriptions,
/// short descriptions and hints to their limits at a character boundary, treat null lists as
/// absent, and retain at most the first 500 entries in each list. Omit blank optional descriptions
/// and omit an input with a blank hint; omit blank or over-limit optional scope and display name.
/// These checks prevent one bad entry from refusing a providers frame.
///
/// Before publishing, producers budget the serialized inventory across the entire providers
/// frame (including copies within probes) to [crate::limits::PROVIDERS_INVENTORY_MAX_BYTES].
/// Drop workspace snapshots by oldest `checkedAt` first, then remove skills and slash commands
/// from the ends of their lists; set `inventoryTruncated` on each entry that loses inventory.
/// This producer policy is required when engines start reporting inventory; this contract slice
/// does not implement the future scan. The independent host frame cap still refuses a whole
/// oversized frame with `payload_too_large` when the remaining envelope itself is too large.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ServerProviderSlashCommandInput {
    #[serde(with = "crate::provider_inventory_validation::s1024")]
    #[ts(as = "String")]
    #[schemars(with = "String", length(min = 1, max = 1024), regex(pattern = r"\S"))]
    pub hint: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ServerProviderSlashCommand {
    #[serde(with = "crate::provider_inventory_validation::s256")]
    #[ts(as = "String")]
    #[schemars(with = "String", length(min = 1, max = 256), regex(pattern = r"\S"))]
    pub name: String,
    #[serde(
        with = "crate::provider_inventory_validation::s1024_opt",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional, as = "Option<String>")]
    #[schemars(with = "String", length(min = 1, max = 1024), regex(pattern = r"\S"))]
    pub description: Option<String>,
    #[serde(
        default,
        deserialize_with = "crate::serde_util::present_nonnull",
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional)]
    #[schemars(with = "ServerProviderSlashCommandInput")]
    pub input: Option<ServerProviderSlashCommandInput>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ServerProviderSkill {
    #[serde(with = "crate::provider_inventory_validation::s256")]
    #[ts(as = "String")]
    #[schemars(with = "String", length(min = 1, max = 256), regex(pattern = r"\S"))]
    pub name: String,
    #[serde(
        with = "crate::provider_inventory_validation::s1024_opt",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional, as = "Option<String>")]
    #[schemars(with = "String", length(min = 1, max = 1024), regex(pattern = r"\S"))]
    pub description: Option<String>,
    #[serde(with = "crate::provider_inventory_validation::s4096")]
    #[ts(as = "String")]
    #[schemars(with = "String", length(min = 1, max = 4096), regex(pattern = r"\S"))]
    pub path: String,
    #[serde(
        with = "crate::provider_inventory_validation::s256_opt",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional, as = "Option<String>")]
    #[schemars(with = "String", length(min = 1, max = 256), regex(pattern = r"\S"))]
    pub scope: Option<String>,
    pub enabled: bool,
    #[serde(
        with = "crate::provider_inventory_validation::s256_opt",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional, as = "Option<String>")]
    #[schemars(with = "String", length(min = 1, max = 256), regex(pattern = r"\S"))]
    pub display_name: Option<String>,
    #[serde(
        with = "crate::provider_inventory_validation::s1024_opt",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional, as = "Option<String>")]
    #[schemars(with = "String", length(min = 1, max = 1024), regex(pattern = r"\S"))]
    pub short_description: Option<String>,
    #[serde(
        default,
        deserialize_with = "crate::serde_util::present_nonnull",
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub user_invocation_only: Option<bool>,
    #[serde(
        default,
        deserialize_with = "crate::serde_util::present_nonnull",
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub user_invocable: Option<bool>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ServerProviderWorkspaceSnapshot {
    #[serde(with = "crate::provider_inventory_validation::s4096")]
    #[ts(as = "String")]
    #[schemars(with = "String", length(min = 1, max = 4096), regex(pattern = r"\S"))]
    pub cwd: String,
    #[serde(
        deserialize_with = "crate::phone::read_time",
        serialize_with = "crate::phone::write_time"
    )]
    #[schemars(regex(pattern = crate::serde_util::RFC3339_PATTERN))]
    pub checked_at: String,
    #[serde(with = "crate::provider_inventory_validation::list500")]
    #[ts(as = "Vec<ServerProviderSlashCommand>")]
    #[schemars(with = "Vec<ServerProviderSlashCommand>", length(max = 500))]
    pub slash_commands: Vec<ServerProviderSlashCommand>,
    #[serde(
        default,
        deserialize_with = "crate::serde_util::present_nonnull",
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub slash_commands_pending: Option<bool>,
    #[serde(with = "crate::provider_inventory_validation::list500")]
    #[ts(as = "Vec<ServerProviderSkill>")]
    #[schemars(with = "Vec<ServerProviderSkill>", length(max = 500))]
    pub skills: Vec<ServerProviderSkill>,
    #[serde(
        default,
        deserialize_with = "crate::serde_util::present_nonnull",
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional)]
    #[schemars(with = "Vec<ProviderOptionDescriptor>")]
    pub option_descriptors: Option<Vec<ProviderOptionDescriptor>>,
    #[serde(
        default,
        deserialize_with = "crate::serde_util::present_nonnull",
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional)]
    #[schemars(with = "Vec<ServerProviderModel>")]
    pub models: Option<Vec<ServerProviderModel>>,
    #[serde(
        default,
        deserialize_with = "crate::serde_util::present_nonnull",
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional)]
    #[schemars(with = "Vec<String>")]
    pub removed_models: Option<Vec<String>>,
    #[serde(
        default,
        deserialize_with = "crate::serde_util::present_nonnull",
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub models_pending: Option<bool>,
}

/// What `EngineFactory::probe()` returns: the v1 `ServerProvider` fields a probe can know
/// (install, version, auth, models). The host adds instance identity and settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProviderProbeResult {
    pub installed: bool,
    pub version: Option<String>,
    /// Version reported by the installed CLI when it differs from `version` (v1).
    #[serde(
        default,
        deserialize_with = "crate::serde_util::present_nullable",
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional)]
    #[schemars(with = "Option<String>")]
    pub installed_version: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub cli: Option<ServerProviderCli>,
    /// Resolved executable path (GOAT 2; v1 kept it in provider settings).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub binary_path: Option<String>,
    pub status: ServerProviderState,
    pub auth: ServerProviderAuth,
    pub models: Vec<ServerProviderModel>,
    /// RFC 3339 UTC timestamp of this probe.
    pub checked_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub message: Option<String>,
    #[serde(
        with = "crate::provider_inventory_validation::list500_opt",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional, as = "Option<Vec<ServerProviderSlashCommand>>")]
    #[schemars(with = "Vec<ServerProviderSlashCommand>", length(max = 500))]
    pub slash_commands: Option<Vec<ServerProviderSlashCommand>>,
    #[serde(
        with = "crate::provider_inventory_validation::list500_opt",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional, as = "Option<Vec<ServerProviderSkill>>")]
    #[schemars(with = "Vec<ServerProviderSkill>", length(max = 500))]
    pub skills: Option<Vec<ServerProviderSkill>>,
    #[serde(
        with = "crate::provider_inventory_validation::list32_opt",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional, as = "Option<Vec<ServerProviderWorkspaceSnapshot>>")]
    #[schemars(with = "Vec<ServerProviderWorkspaceSnapshot>", length(max = 32))]
    pub workspace_snapshots: Option<Vec<ServerProviderWorkspaceSnapshot>>,
}
