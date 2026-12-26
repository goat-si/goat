//! Unified Personal Extensible Bot Connector contracts (Phase 1).
//!
//! Wire & persisted metadata for Tier 1 (Standard MCP+), Tier 2 (Declarative Phase 2 metadata),
//! Tier 3 (Bidirectional Sidecar metadata), Bot connector bindings, 4-tuple Standing Grants,
//! human-only install & Draft->Send approval previews, and Wave 1 Starter Catalog entries.
//!
//! Secret invariant: no raw OAuth token, API key, client secret, or PKCE verifier ever appears in
//! any type in this module.

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::decision::ApprovalOrigin;
use crate::skills_mcp::is_valid_mcp_server_name;

/// Maximum characters allowed in connector custom instructions.
pub const CONNECTOR_INSTRUCTIONS_MAX_CHARS: usize = 4096;
/// Maximum literal tool names in one bot connector grant.
pub const CONNECTOR_ALLOWED_TOOLS_MAX: usize = 256;
/// Maximum accounts listed in one bot connector grant.
pub const CONNECTOR_ALLOWED_ACCOUNTS_MAX: usize = 64;
/// Registered mobile app URL schemes accepted for OAuth return links (connector and account sign-in).
pub const CONNECTOR_MOBILE_SCHEMES: [&str; 5] = [
    "goat2",
    "goat2-dev",
    "goat2-preview",
    "goat2-native",
    "goat2-native-dev",
];
/// Path segment used for mobile connector OAuth deep-link returns (never carries raw tokens/codes).
pub const CONNECTOR_MOBILE_CALLBACK_HOST_PATH: &str = "oauth/connector-callback";
/// HTTP path for local-UI and owner-phone connector snapshot.
pub const CONNECTORS_SNAPSHOT_PATH: &str = "/api/connectors/snapshot";
/// HTTP path for installing a connector from catalog or custom config.
pub const CONNECTORS_INSTALL_PATH: &str = "/api/connectors/install";
/// HTTP path for updating connector settings, instructions, accounts, or bot scopes.
pub const CONNECTORS_UPDATE_PATH: &str = "/api/connectors/update";
/// HTTP path for uninstalling a connector.
pub const CONNECTORS_UNINSTALL_PATH: &str = "/api/connectors/uninstall";
/// HTTP path for restarting/re-probing a connector.
pub const CONNECTORS_RESTART_PATH: &str = "/api/connectors/restart";
/// HTTP path for revoking a standing grant.
pub const CONNECTORS_STANDING_GRANT_REVOKE_PATH: &str = "/api/connectors/standing-grants/revoke";
/// HTTP path for human-only approval of pending install or Draft->Send cards.
pub const CONNECTORS_APPROVAL_DECIDE_PATH: &str = "/api/connectors/approvals/approve";
/// HTTP path for write-only vault secret entry for a connector.
pub const CONNECTORS_VAULT_SECRET_PATH: &str = "/api/connectors/vault-secret";
/// HTTP path for connector OAuth login (phone + local UI).
pub const CONNECTORS_OAUTH_LOGIN_PATH: &str = "/api/connectors/oauth/login";
/// HTTP path for connector OAuth callback completion (paste fallback / mobile relay).
pub const CONNECTORS_OAUTH_COMPLETE_PATH: &str = "/api/connectors/oauth/complete";
/// HTTP path for connector OAuth revoke.
pub const CONNECTORS_OAUTH_REVOKE_PATH: &str = "/api/connectors/oauth/revoke";
/// HTTP path for setting (or clearing) one per-tool approval tier in the Connectors Hub.
pub const CONNECTORS_TOOL_TIER_PATH: &str = "/api/connectors/tool-tiers";
/// HTTP path for setting the tier of write tools that have no tier of their own.
pub const CONNECTORS_DEFAULT_WRITE_TIER_PATH: &str = "/api/connectors/default-write-tier";
/// HTTP path for removing one per-bot read-only "always allow" record.
pub const CONNECTORS_BOT_READONLY_ALLOW_REVOKE_PATH: &str =
    "/api/connectors/bot-readonly-allows/revoke";

/// Validates a connector ID (identical to `McpServerName`: `^[a-z0-9][a-z0-9-]{0,39}$`, not `"goat"`).
pub fn is_valid_connector_id(id: &str) -> bool {
    !id.eq_ignore_ascii_case("goat")
        && !id.eq_ignore_ascii_case("core")
        && !id.eq_ignore_ascii_case("system")
        && is_valid_mcp_server_name(id)
}

/// Validates a multi-account identifier (`^[a-z0-9][a-z0-9-]{0,39}$`).
pub fn is_valid_connector_account_id(account_id: &str) -> bool {
    is_valid_mcp_server_name(account_id)
}

/// Returns `true` when `scheme` is one of the registered GOAT mobile URL schemes.
pub fn is_valid_mobile_oauth_scheme(scheme: &str) -> bool {
    CONNECTOR_MOBILE_SCHEMES.contains(&scheme)
}

/// Canonical storage key for OAuth records: default account uses `server` verbatim for backward
/// compatibility; named secondary accounts use `"{server}#account-{account_id}"`.
pub fn oauth_storage_key(server: &str, account_id: Option<&str>) -> String {
    match account_id
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != "default")
    {
        Some(id) => format!("{server}#account-{id}"),
        None => server.to_owned(),
    }
}

/// Connector execution tier.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ConnectorTier {
    Tier1Mcp,
    Tier2Declarative,
    Tier3Sidecar,
}

/// How a connector entered the host registry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ConnectorOrigin {
    LocalOwner,
    Catalog,
    ImportedUrl,
    ImportedArchive,
    ChatDrafted,
}

/// Where a connector executes.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ConnectorPlacement {
    LocalHost,
    MachineBound {
        #[serde(rename = "machineId")]
        machine_id: String,
    },
    RemoteUrl,
}

/// Authoritative onboarding state machine (only host verifier transitions to `Connected`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ConnectorOnboardingState {
    Draft,
    PendingApproval,
    Installing,
    NeedsAuth,
    AuthInProgress,
    Verifying,
    Connected,
    NeedsReconsent,
    Failed,
    Expired,
    Disabled,
}

/// Runtime health status of an installed connector.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ConnectorHealthStatus {
    Healthy,
    NeedsAuth,
    Refused,
    Unreachable,
    Stopped,
    Degraded,
    NeedsReconsent,
}

/// Honest per-provider authentication mode shown in catalog & setup flows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ConnectorAuthMode {
    OauthDcr,
    OauthCimdOrByo,
    OauthByoClientId,
    LocalStdio,
    FirstPartyChannel,
    Phase2Declarative,
}

/// Bot-level connector access level (`Off | ReadOnly | ReadWrite`).
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum ConnectorAccessLevel {
    #[default]
    Off,
    ReadOnly,
    ReadWrite,
}

impl ConnectorAccessLevel {
    /// Numeric privilege rank used for narrowing checks.
    pub const fn rank(self) -> u8 {
        match self {
            Self::Off => 0,
            Self::ReadOnly => 1,
            Self::ReadWrite => 2,
        }
    }
}

/// Per-connector approval override on a bot binding.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum ConnectorApprovalMode {
    #[default]
    Inherit,
    AlwaysAsk,
    StandingGrantsAllowed,
}

/// Non-Turing Phase 2 declarative recipe classification (D2=A metadata hook).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum DeclarativeRecipeKind {
    GenericRestApiKey,
    InboundOutboundWebhook,
    SmartHomeRest,
}

/// Availability of a starter catalog entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum StarterCatalogAvailability {
    Ready,
    Phase2Declarative,
}

/// Catalog category grouping for Hub filters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ConnectorCatalogCategory {
    OfficialRemoteMcp,
    GoogleWorkspace,
    LocalDesktopMcp,
    FirstPartyChannel,
    DeclarativeTemplate,
}

crate::open_enum! {
    /// What a catalog entry is for, in the person's terms. Clients build their filter chips from the
    /// topics present in the catalog and never show an empty one. A topic of a newer host has no chip.
    pub enum ConnectorTopic {
        Productivity => "productivity",
        Communication => "communication",
        Developer => "developer",
        Design => "design",
        Device => "device",
    }
}

crate::open_enum! {
    /// Why nobody can connect a catalog entry yet. Clients show the entry as unavailable with this
    /// reason and offer no connect action, also for a reason they do not know.
    pub enum ConnectorUnavailableReason {
        /// The service only lets in apps it has approved, and GOAT is not approved yet.
        NeedsProviderApproval => "needs_provider_approval",
        /// The companion program this entry runs is not published yet.
        NotReleased => "not_released",
    }
}

/// Metadata-only reference to one signed-in account slot of a connector (zero raw tokens).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ConnectorAccountRef {
    pub id: String,
    /// The person's own name for the slot, or the account the app named at sign-in. Equal to `id` when
    /// neither is known.
    pub label: String,
    pub auth_kind: String,
    #[serde(default)]
    pub is_default: bool,
    #[serde(default)]
    pub needs_sign_in: bool,
}

/// Tier-specific connector specification.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(tag = "tierKind", rename_all = "snake_case")]
pub enum ConnectorTierSpec {
    Mcp {
        transport: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        url: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        command: Option<String>,
        #[serde(default)]
        args: Vec<String>,
        #[serde(default)]
        oauth_supported: bool,
        #[serde(default)]
        byo_client_id_supported: bool,
        #[serde(default)]
        requires_macos_automation: bool,
        #[serde(default)]
        requires_draft_to_send_approval: bool,
    },
    DeclarativePhase2 {
        recipe_kind: DeclarativeRecipeKind,
        schema_version: u32,
        non_turing_only: bool,
    },
    Sidecar {
        slot_id: String,
    },
}

/// Persisted and wire connector manifest record (`<dataDir>/connectors/<id>.json`, zero secrets).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ConnectorManifestRecord {
    pub id: String,
    pub display_name: String,
    pub tier: ConnectorTier,
    pub origin: ConnectorOrigin,
    pub placement: ConnectorPlacement,
    pub enabled: bool,
    pub onboarding_state: ConnectorOnboardingState,
    #[serde(default)]
    pub accounts: Vec<ConnectorAccountRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub custom_instructions: Option<String>,
    pub surface_hash: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub consented_surface_hash: Option<String>,
    pub health: ConnectorHealthStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub health_detail: Option<String>,
    pub spec: ConnectorTierSpec,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub catalog_preset_id: Option<String>,
}

/// Per-connector grant attached to a bot profile.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BotConnectorGrant {
    pub access: ConnectorAccessLevel,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub allowed_accounts: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub allowed_tools: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub approval_override: Option<ConnectorApprovalMode>,
}

/// Per-bot connector bindings (`BotProfile.connectors`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BotConnectorBindings {
    /// Fallback access level for connectors not explicitly listed in `connectors`.
    #[serde(default)]
    pub default_access: ConnectorAccessLevel,
    /// Monotonically incremented by the host whenever bindings change.
    #[serde(default)]
    pub policy_version: u64,
    #[serde(default)]
    pub connectors: BTreeMap<String, BotConnectorGrant>,
}

impl BotConnectorBindings {
    /// Returns `true` when `next` narrows any permission compared to `previous`.
    pub fn narrowed(
        previous: Option<&BotConnectorBindings>,
        next: Option<&BotConnectorBindings>,
    ) -> bool {
        let Some(after) = next else {
            return false;
        };
        let Some(before) = previous else {
            // Going from unrestricted (`None`) to any explicit binding with < ReadWrite default or restricted grants narrows.
            return after.default_access != ConnectorAccessLevel::ReadWrite
                || after.connectors.values().any(|g| {
                    g.access != ConnectorAccessLevel::ReadWrite
                        || g.allowed_accounts.is_some()
                        || g.allowed_tools.is_some()
                        || matches!(g.approval_override, Some(ConnectorApprovalMode::AlwaysAsk))
                });
        };
        if after.default_access.rank() < before.default_access.rank() {
            return true;
        }
        // Check every connector present in before or after.
        for id in before.connectors.keys().chain(after.connectors.keys()) {
            let prev_access = before
                .connectors
                .get(id)
                .map(|g| g.access)
                .unwrap_or(before.default_access);
            let next_access = after
                .connectors
                .get(id)
                .map(|g| g.access)
                .unwrap_or(after.default_access);
            if next_access.rank() < prev_access.rank() {
                return true;
            }
            // Without access there was no account, tool or free approval to take away.
            if prev_access == ConnectorAccessLevel::Off {
                continue;
            }
            if let Some(after_grant) = after.connectors.get(id) {
                let prev_grant = before.connectors.get(id);
                if let Some(after_accounts) = &after_grant.allowed_accounts {
                    match prev_grant.and_then(|g| g.allowed_accounts.as_ref()) {
                        None => return true,
                        Some(prev_accounts) => {
                            if prev_accounts.iter().any(|a| !after_accounts.contains(a)) {
                                return true;
                            }
                        }
                    }
                }
                if let Some(after_tools) = &after_grant.allowed_tools {
                    match prev_grant.and_then(|g| g.allowed_tools.as_ref()) {
                        None => return true,
                        Some(prev_tools) => {
                            if prev_tools.iter().any(|t| !after_tools.contains(t)) {
                                return true;
                            }
                        }
                    }
                }
                if matches!(
                    after_grant.approval_override,
                    Some(ConnectorApprovalMode::AlwaysAsk)
                ) && !matches!(
                    prev_grant.and_then(|g| g.approval_override),
                    Some(ConnectorApprovalMode::AlwaysAsk)
                ) {
                    return true;
                }
            }
        }
        false
    }
}

/// 4-tuple standing grant record (`[account_id, connector_id, action, recipient_or_target]`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct StandingGrantRecord {
    pub grant_id: String,
    pub account_id: String,
    pub connector_id: String,
    pub action: String,
    pub recipient_or_target: String,
    pub created_at_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub label: Option<String>,
}

/// Failure-only structured agent hint class (never emitted on successful responses).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ConnectorHintKind {
    InsufficientScope,
    AccountRequiredOrInvalid,
    AuthConfigMissing,
    SignInExpired,
}

/// One structured failure hint attached to an error response.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ConnectorFailureHint {
    pub kind: ConnectorHintKind,
    pub summary: String,
    pub action_label: String,
}

/// Human-only pending connector approval preview (install preview or email Draft->Send).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ConnectorApprovalPreview {
    #[serde(rename_all = "camelCase")]
    InstallPreview {
        approval_id: String,
        approval_hash: String,
        connector_id: String,
        display_name: String,
        placement: ConnectorPlacement,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        server_url: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        command: Option<String>,
        #[serde(default)]
        args: Vec<String>,
        #[serde(default)]
        allowed_domains: Vec<String>,
        #[serde(default)]
        scopes: Vec<String>,
        requested_access: ConnectorAccessLevel,
        #[serde(default)]
        allowed_accounts: Vec<String>,
        #[serde(default)]
        read_tools: Vec<String>,
        #[serde(default)]
        write_tools: Vec<String>,
        #[serde(default)]
        external_send_tools: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        origin: Option<ApprovalOrigin>,
        expires_at_ms: i64,
    },
    #[serde(rename_all = "camelCase")]
    DraftToSend {
        approval_id: String,
        approval_hash: String,
        connector_id: String,
        account_id: String,
        from_label: String,
        #[serde(default)]
        to: Vec<String>,
        #[serde(default)]
        cc: Vec<String>,
        #[serde(default)]
        bcc: Vec<String>,
        subject: String,
        body_preview: String,
        #[serde(default)]
        attachment_names: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        draft_id: Option<String>,
        /// SHA-256 over full canonical immutable payload (full text/HTML body, attachment digests,
        /// all recipients including Bcc, resolved draft digest, and policy_version).
        effective_payload_hash: String,
        policy_version: u64,
        enforced_even_at_full_access: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        origin: Option<ApprovalOrigin>,
        expires_at_ms: i64,
    },
    /// A connector tool call held for a person: an external send, a high-risk one-shot action, or
    /// a write whose tier is [ToolApprovalTier::NeedsApproval] (or an auto review that did not
    /// allow it). Approving issues a single-use receipt bound to `request_id` and
    /// `effective_payload_hash` (1 hour); the agent's identical retry consumes it at dispatch.
    #[serde(rename_all = "camelCase")]
    ExternalAction {
        approval_id: String,
        approval_hash: String,
        request_id: crate::ids::RequestId,
        connector_id: String,
        account_id: String,
        tool_name: String,
        action_class: ExternalActionClass,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        recipient_or_target: Option<String>,
        /// Canonical JSON of the call's arguments, cut to 2,000 characters.
        arguments_preview: String,
        effective_payload_hash: String,
        policy_version: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        bot_id: Option<String>,
        /// Scopes the host accepts for this card; always contains [ApprovalDecisionScope::Once].
        allowed_scopes: Vec<ApprovalDecisionScope>,
        /// Why the call was held (`needs_approval`, `auto_review_escalated`, `external_send`,
        /// `high_risk_one_shot`).
        reason: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        origin: Option<ApprovalOrigin>,
        expires_at_ms: i64,
    },
}

/// One tool on a connector's consented surface, as the tier picker shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ConnectorToolSummary {
    pub tool_name: String,
    /// The host's own classification (never the server's hints). Only [ExternalActionClass::ReadOnly]
    /// tools may get [ToolApprovalTier::AlwaysAllow].
    pub action_class: ExternalActionClass,
}

/// Host classification shown on an [ConnectorApprovalPreview::ExternalAction] card.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ExternalActionClass {
    /// Read-only by the host's verified tool-name check (held only by an explicit tier).
    ReadOnly,
    /// A write that is not an external send.
    Write,
    /// A message, invite, share or publish that leaves the account.
    ExternalSend,
    /// Payments, account deletion and other one-shot effects (never a standing grant).
    HighRiskOneShot,
}

/// Builtin Wave 1 starter catalog entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct StarterCatalogEntry {
    pub id: String,
    pub display_name: String,
    pub category: ConnectorCatalogCategory,
    pub tier: ConnectorTier,
    pub availability: StarterCatalogAvailability,
    pub auth_mode: ConnectorAuthMode,
    #[serde(default)]
    pub requires_app_registration: bool,
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub default_url: Option<String>,
    pub transport: String,
    #[serde(default)]
    pub oauth_supported: bool,
    #[serde(default)]
    pub byo_client_id_supported: bool,
    #[serde(default)]
    pub requires_draft_to_send_approval: bool,
    #[serde(default)]
    pub macos_only: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub guidance_note: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub channel_platform: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub phase2_recipe_kind: Option<DeclarativeRecipeKind>,
    /// Absent from a host before this field. Clients then list the entry under All only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub topic: Option<ConnectorTopic>,
    /// The host's short list of entries to introduce first.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub featured: bool,
    /// Set when the entry cannot be connected yet. The host refuses to install it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub unavailable_reason: Option<ConnectorUnavailableReason>,
    /// This host signs in with GOAT's own approved OAuth client, so the person needs none even when
    /// `requires_app_registration` is set. Absent means no.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub managed_oauth_client: bool,
}

/// Unified channel status summary surfaced inside the Connectors Hub.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ConnectorChannelSummary {
    pub platform: String,
    pub display_name: String,
    pub connected: bool,
    pub settings_path: String,
}

/// Unified snapshot returned by `GET /api/connectors/snapshot`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ConnectorsSnapshot {
    pub machine_id: String,
    pub is_local: bool,
    #[serde(default)]
    pub connectors: Vec<ConnectorManifestRecord>,
    #[serde(default)]
    pub catalog: Vec<StarterCatalogEntry>,
    #[serde(default)]
    pub channels: Vec<ConnectorChannelSummary>,
    #[serde(default)]
    pub standing_grants: Vec<StandingGrantRecord>,
    #[serde(default)]
    pub pending_approvals: Vec<ConnectorApprovalPreview>,
    #[serde(default)]
    pub bot_connector_scopes_supported: bool,
    /// Per-tool approval tiers set in the Connectors Hub.
    #[serde(default)]
    pub tool_tiers: Vec<ToolApprovalTierRecord>,
    /// Per-bot read-only "always allow" records.
    #[serde(default)]
    pub bot_read_only_allows: Vec<BotReadOnlyAllowRecord>,
    /// Tools each connector has shown on its consented surface (any account), for the per-tool
    /// tier picker. Keyed by connector id; tool names sorted.
    #[serde(default)]
    pub connector_tools: BTreeMap<String, Vec<ConnectorToolSummary>>,
    /// The tier a write tool without its own tier gets. Absent keeps the D5 defaults (external
    /// sends and high-risk actions ask, other writes run).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub default_write_tier: Option<ToolApprovalTier>,
    /// Catalog ids suggested from what this host already has connected, best first. Never an entry
    /// that is installed or connected. Empty when nothing relevant is connected.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(optional, as = "Option<Vec<String>>")]
    pub recommended_ids: Vec<String>,
    /// The names of the tools each connector in `needs_reconsent` asks to use, so the person sees them
    /// before allowing it. Keyed by connector id. An id is missing when the host has not read the list
    /// since it started.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    #[ts(optional, as = "Option<BTreeMap<String, Vec<String>>>")]
    pub review_tools: BTreeMap<String, Vec<String>>,
    /// The same tools with the host's own classification of each.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    #[ts(optional, as = "Option<BTreeMap<String, Vec<ConnectorToolSummary>>>")]
    pub review_tool_details: BTreeMap<String, Vec<ConnectorToolSummary>>,
    /// Catalog ids with `requiresAppRegistration` whose OAuth client is already saved on this host,
    /// so sign-in can start without the setup form.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(optional, as = "Option<Vec<String>>")]
    pub own_client_ids: Vec<String>,
    /// Google Workspace AI-transfer policy of the default provider sign-in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub google_ai_transfer: Option<crate::GoogleAiTransferPolicyState>,
    /// The same per bot, keyed by bot id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub google_ai_transfer_per_bot: Option<BTreeMap<String, crate::GoogleAiTransferPolicyState>>,
    /// The same per receiver, keyed by provider instance id or reserved voice and media id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub google_ai_transfer_per_provider:
        Option<BTreeMap<String, crate::GoogleAiTransferPolicyState>>,
    /// Google Workspace connectors whose sign-in Google refused to renew. That answer does not say
    /// whether the person revoked access, so nothing was deleted. Ask: sign in again, or disconnect
    /// and delete the data.
    #[serde(default)]
    pub needs_reauth_or_disconnect_purge: Vec<String>,
    /// Whether the client that asked may offer new Google Workspace connections: this host removes the
    /// data at a disconnect, it enforces the person's choice about AI transfer, and the client said that
    /// it shows the disconnect preview ([GOOGLE_DISCONNECT_PREVIEW_CAPABILITY]). False or absent means
    /// that new connections stay closed.
    #[serde(default)]
    pub google_disconnect_purge_supported: bool,
    /// Connectors whose data stayed after an ordinary sign-out or removal. Never say that it was
    /// deleted: offer the disconnect preview, which works without the connector.
    #[serde(default)]
    pub google_data_pending_purge: Vec<crate::GoogleDataPendingPurge>,
}

/// Query key of `GET /api/connectors/snapshot` with what the client can show, separated by commas.
pub const CONNECTORS_CLIENT_CAPABILITIES_PARAM: &str = "clientCapabilities";
/// The client shows the disconnect preview and what could not be removed, and asks before it sends
/// `confirmPurge: true`.
pub const GOOGLE_DISCONNECT_PREVIEW_CAPABILITY: &str = "googleDisconnectPreview";

/// Request body for `POST /api/connectors/approvals/approve`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ConnectorApprovalDecisionRequest {
    pub approval_id: String,
    pub approval_hash: String,
    pub approve: bool,
    /// What an approval covers. Absent means [ApprovalDecisionScope::Once]. The host validates the
    /// scope against the pending card and answers `400` for a scope the card does not offer (any
    /// "always" scope on a write or external send, a standing grant on a forbidden action).
    #[serde(default, skip_serializing_if = "ApprovalDecisionScope::is_once")]
    #[ts(optional, as = "Option<ApprovalDecisionScope>")]
    pub scope: ApprovalDecisionScope,
}

/// Per-tool approval tier chosen in the Connectors Hub.
///
/// Precedence is fixed and never relaxed by a tier: the host's non-consuming D5 check runs first
/// (permanent email deletion stays blocked, email sends and high-risk one-shot actions always need
/// a human receipt), then the tier, then the single-use receipt is consumed at dispatch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ToolApprovalTier {
    /// Runs without asking. Only for host-verified read-only tool names.
    AlwaysAllow,
    /// A tool-less classifier decides; any untrusted input in the run, a timeout, an error or low
    /// confidence falls back to [ToolApprovalTier::NeedsApproval].
    AutoReview,
    /// Every call waits for a person.
    NeedsApproval,
    /// Never runs and is hidden from the agent's tool list.
    Blocked,
}

/// One per-tool tier (`connector_id`, `tool_name`) set in the Connectors Hub.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ToolApprovalTierRecord {
    pub connector_id: String,
    pub tool_name: String,
    pub tier: ToolApprovalTier,
    pub updated_at_ms: i64,
}

/// Request body for `POST /api/connectors/tool-tiers`. `tier: null` clears the tool's tier.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ConnectorToolTierUpdateRequest {
    pub connector_id: String,
    pub tool_name: String,
    #[serde(default)]
    pub tier: Option<ToolApprovalTier>,
}

/// Request body for `POST /api/connectors/default-write-tier`. Only `needs_approval`,
/// `auto_review` or `null` (the D5 defaults) are accepted; anything else is `400`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ConnectorDefaultWriteTierRequest {
    #[serde(default)]
    pub tier: Option<ToolApprovalTier>,
}

/// Request body for `POST /api/connectors/bot-readonly-allows/revoke`.
pub type BotReadOnlyAllowRevokeRequest = BotReadOnlyAllowRecord;

/// A per-bot "always allow" for one exact read-only tool on one account. Kept apart from standing
/// grants; the host refuses to store one for a write or external-send tool.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BotReadOnlyAllowRecord {
    pub bot_id: String,
    pub connector_id: String,
    pub account_id: String,
    pub tool_name: String,
}

/// What a person's approval covers on a connector approval card.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalDecisionScope {
    /// This one call only (a single-use receipt bound to the card's request id and payload hash).
    #[default]
    Once,
    /// Every later call of this exact read-only tool by this bot on this account.
    AlwaysForThisBotReadOnly,
    /// An exact 4-tuple standing grant (account, connector, action, recipient or target).
    StandingGrantExact,
}

impl ApprovalDecisionScope {
    /// `true` for [ApprovalDecisionScope::Once] (the wire default, left out when serialized).
    pub const fn is_once(&self) -> bool {
        matches!(self, Self::Once)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mcp_oauth::{McpOAuthErrorCode, McpOAuthLoginRequest};

    #[test]
    fn connector_mobile_schemes_allow_native_and_reject_lookalikes() {
        assert_eq!(
            CONNECTOR_MOBILE_SCHEMES.as_slice(),
            &[
                "goat2",
                "goat2-dev",
                "goat2-preview",
                "goat2-native",
                "goat2-native-dev",
            ]
        );

        for allowed in [
            "goat2",
            "goat2-dev",
            "goat2-preview",
            "goat2-native",
            "goat2-native-dev",
        ] {
            assert!(
                is_valid_mobile_oauth_scheme(allowed),
                "expected scheme {allowed:?} to be allowed"
            );
        }

        // Case-sensitive exact matching; legacy `goat` and look-alikes must be refused.
        for rejected in [
            "",
            "goat",
            "goat2-native-evil",
            "goat2-nativedev",
            "goat2-native.dev",
            "goat2-native-dev-extra",
            "GOAT2-NATIVE",
            "GOAT2-NATIVE-DEV",
            "GOAT2",
            "goat2-native://oauth/callback",
            "goat2-native:8080",
            " goat2-native",
            "goat2-native ",
        ] {
            assert!(
                !is_valid_mobile_oauth_scheme(rejected),
                "expected scheme {rejected:?} to be rejected"
            );
        }
    }

    #[test]
    fn mcp_oauth_login_request_validates_native_mobile_schemes() {
        let make_req = |scheme: &str| McpOAuthLoginRequest {
            server: "github".to_owned(),
            account_id: None,
            account_label: None,
            client_id: None,
            scopes: None,
            return_to_mobile_app: true,
            mobile_scheme: Some(scheme.to_owned()),
        };

        for allowed in [
            "goat2",
            "goat2-dev",
            "goat2-preview",
            "goat2-native",
            "goat2-native-dev",
        ] {
            assert_eq!(
                make_req(allowed).validate(),
                Ok(()),
                "expected McpOAuthLoginRequest to accept mobile_scheme={allowed:?}"
            );
        }

        for rejected in [
            "goat",
            "goat2-native-evil",
            "goat2-nativedev",
            "goat2-native.dev",
            "GOAT2-NATIVE",
            "GOAT2-NATIVE-DEV",
        ] {
            assert_eq!(
                make_req(rejected).validate(),
                Err(McpOAuthErrorCode::InvalidRequest),
                "expected McpOAuthLoginRequest to reject mobile_scheme={rejected:?}"
            );
        }
    }

    /// A list on one side takes nothing away from a side that has no access at all.
    #[test]
    fn no_access_is_never_wider_than_a_list() {
        let limited = BotConnectorBindings {
            connectors: BTreeMap::from([(
                "linear".to_owned(),
                BotConnectorGrant {
                    access: ConnectorAccessLevel::ReadWrite,
                    allowed_accounts: Some(vec!["work".into()]),
                    allowed_tools: Some(vec!["a".into()]),
                    approval_override: Some(ConnectorApprovalMode::AlwaysAsk),
                },
            )]),
            ..Default::default()
        };
        let nothing = BotConnectorBindings::default();
        assert!(!BotConnectorBindings::narrowed(
            Some(&nothing),
            Some(&limited)
        ));
        let everything = BotConnectorBindings {
            default_access: ConnectorAccessLevel::ReadWrite,
            ..Default::default()
        };
        assert!(BotConnectorBindings::narrowed(
            Some(&everything),
            Some(&limited)
        ));
    }
}
