//! Provider setup on the host wire: the provider list entries, install and sign-in flows, and the ACP
//! registry search/prepare results behind the `subscribe_providers` / `provider_*` commands.
//!
//! Lifted from GOAT v1 (goat origin/dev 916b5ccc): `packages/contracts/src/server.ts` (`ServerProvider`
//! subset), `providerSetup.ts` (`ProviderAuthState`, `ProviderAuthMethod`, `ProviderAuthInteraction`,
//! `ProviderInstallState`) and `acpRegistry.ts` (search and prepare results). Field names and literals
//! are v1's; v1 string length checks are not carried (the host bounds provider input).

use crate::{ProviderCapabilities, ProviderInstanceId, ProviderProbeResult};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;
/// v1 `ServerProvider.setup`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProviderSetup {
    pub can_authenticate: bool,
    pub can_install: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub documentation_url: Option<String>,
}

/// v1 `ProviderAuthState.phase`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ProviderAuthPhase {
    Idle,
    Starting,
    Waiting,
    Verifying,
    Succeeded,
    Failed,
    Cancelled,
}

/// v1 `ProviderAuthMethod.type`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ProviderAuthMethodType {
    Agent,
    Terminal,
    Credentials,
}

/// v1 `ProviderInstallState.phase`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ProviderInstallPhase {
    Idle,
    Downloading,
    Extracting,
    Verifying,
    Succeeded,
    Failed,
    Cancelled,
}

/// v1 `ProviderInstallState.source`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ProviderInstallSource {
    Managed,
    Local,
}

/// v1 `AcpRegistryDistribution`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum AcpRegistryDistribution {
    Binary,
    Npx,
    Uvx,
}

/// v1 `AcpRegistryIntegrity`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum AcpRegistryIntegrity {
    Sha256,
    Registry,
}

/// v1 `ProviderAuthMethod`: one way to sign in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProviderAuthMethod {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub account_email: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub can_remove: Option<bool>,
    pub name: String,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<String>")]
    pub description: Option<String>,
    pub r#type: ProviderAuthMethodType,
}

/// A response may contain credentials or typed secrets. Never log or persist the containing
/// frame (including goat.jsonl and tracing).
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum ProviderAuthResponse {
    Browser {
        action: ProviderAuthBrowserAction,
    },
    Terminal {
        #[serde(with = "crate::serde_util::auth_terminal_data")]
        #[ts(as = "String")]
        #[schemars(with = "String", length(max = 4096))]
        data: String,
        #[serde(
            default,
            deserialize_with = "crate::serde_util::present_nonnull",
            skip_serializing_if = "Option::is_none"
        )]
        #[ts(optional)]
        #[schemars(with = "ProviderAuthTerminalSize")]
        size: Option<ProviderAuthTerminalSize>,
    },
    Credentials {
        #[serde(with = "crate::serde_util::auth_values")]
        #[ts(as = "std::collections::BTreeMap<String, String>")]
        #[schemars(schema_with = "auth_values_schema")]
        values: std::collections::BTreeMap<String, String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ProviderAuthBrowserAction {
    Accept,
    Decline,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
pub struct ProviderAuthTerminalSize {
    #[serde(with = "crate::serde_util::auth_cols")]
    #[ts(as = "u16")]
    #[schemars(with = "u16", range(min = 1, max = 500))]
    pub cols: u16,
    #[serde(with = "crate::serde_util::auth_rows")]
    #[ts(as = "u16")]
    #[schemars(with = "u16", range(min = 1, max = 200))]
    pub rows: u16,
}

fn auth_values_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
    schemars::json_schema!({"type": "object", "maxProperties": 16,
        "propertyNames": {"type": "string", "minLength": 1, "maxLength": 128,
          "pattern": r"\S"},
        "additionalProperties": {"type": "string", "maxLength": 16384}})
}

impl std::fmt::Debug for ProviderAuthResponse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Browser { action } => f.debug_struct("Browser").field("action", action).finish(),
            Self::Terminal { size, .. } => f
                .debug_struct("Terminal")
                .field("data", &"<redacted>")
                .field("size", size)
                .finish(),
            Self::Credentials { values } => {
                let redacted: std::collections::BTreeMap<_, _> =
                    values.keys().map(|k| (k, "<redacted>")).collect();
                f.debug_struct("Credentials")
                    .field("values", &redacted)
                    .finish()
            }
        }
    }
}

/// The address a browser came back to after a sign-in (`provider_auth_complete`, v1
/// `ProviderAuthCompleteInput.callbackUrl`: trimmed, non-empty, at most 16384 UTF-16 units). It holds
/// the sign-in code, so `Debug` never shows it.
#[derive(Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct SignInCallbackUrl(String);

impl SignInCallbackUrl {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for SignInCallbackUrl {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SignInCallbackUrl(<redacted>)")
    }
}

impl<'de> Deserialize<'de> for SignInCallbackUrl {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(d)?;
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.encode_utf16().count() > 16_384 {
            // Never quotes the value.
            return Err(serde::de::Error::custom("invalid sign-in callback address"));
        }
        Ok(Self(trimmed.to_owned()))
    }
}

/// v1 `ProviderAuthInteraction`: what the person must do next in a sign-in flow.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ProviderAuthInteraction {
    Browser {
        id: String,
        /// v1 `SignInUrl`: http(s) only.
        #[serde(with = "crate::serde_util::sign_in_url")]
        #[ts(as = "String")]
        #[schemars(
            with = "String",
            length(min = 1, max = 16384),
            regex(
                pattern = r"^[Hh][Tt][Tt][Pp][Ss]?://(?:[\s\S]*[^\t\n\v\f\r \u00a0\u1680\u2000-\u200a\u2028\u2029\u202f\u205f\u3000\ufeff])?$"
            )
        )]
        url: String,
        requires_consent: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        accepts_callback: Option<bool>,
    },
    DeviceCode {
        id: String,
        /// v1 `SignInUrl`: http(s) only.
        #[serde(with = "crate::serde_util::sign_in_url")]
        #[ts(as = "String")]
        #[schemars(
            with = "String",
            length(min = 1, max = 16384),
            regex(
                pattern = r"^[Hh][Tt][Tt][Pp][Ss]?://(?:[\s\S]*[^\t\n\v\f\r \u00a0\u1680\u2000-\u200a\u2028\u2029\u202f\u205f\u3000\ufeff])?$"
            )
        )]
        url: String,
        user_code: String,
    },
    Terminal {
        id: String,
        output: String,
        /// v1 non-negative integer, within the safe wire integer range.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            with = "crate::serde_util::safe_u64_opt"
        )]
        #[ts(optional, as = "Option<u64>")]
        #[schemars(with = "Option<u64>")]
        output_offset: Option<u64>,
        /// True when the terminal login flow also captured a loopback OAuth callback URL and
        /// accepts manual or relayed completion via `provider_auth_complete`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        accepts_callback: Option<bool>,
    },
    Credentials {
        id: String,
        fields: Vec<ProviderCredentialField>,
    },
}
/// v1 credentials interaction field.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
pub struct ProviderCredentialField {
    pub name: String,
    pub label: String,
    pub secret: bool,
}
/// v1 `ProviderAuthState.credentialOwner`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum CredentialOwner {
    Provider,
    /// GOAT holds the credential. Written as `t3` until every peer reads `goat2`.
    #[serde(rename = "t3", alias = "goat2")]
    Goat2,
}
/// Status of the home host's automatic loopback OAuth callback relay for a remote provider sign-in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ProviderLoopbackRelayState {
    /// Home host bound an ephemeral single-use loopback listener on the browser's machine.
    Active,
    /// The callback port is already occupied on the home host; paste the localhost URL manually.
    PortBusy,
    /// Automatic relay is unavailable for this client (for example a remote web or mobile viewer).
    Unsupported,
}
crate::open_enum! {
    /// Why the host refused a sign-in the provider had accepted.
    pub enum ProviderAuthFailureReason {
    /// Another entry of the same provider is already signed in to this account.
    DuplicateAccount => "duplicate_account",
    }
}
/// A refused sign-in and the entry it conflicts with. Names no email or token.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProviderAuthFailure {
    pub reason: ProviderAuthFailureReason,
    /// The entry that already uses the account.
    pub instance_id: ProviderInstanceId,
    /// The name a person gave that entry.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub alias: Option<String>,
}
/// v1 `ProviderAuthState` (`provider_auth_*` results). `authorizationUrl` carries an engine `AuthRequired` URL.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProviderAuthState {
    pub instance_id: ProviderInstanceId,
    pub phase: ProviderAuthPhase,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<String>")]
    pub flow_id: Option<String>,
    /// v1 `SignInUrl`: http(s) only; carries an engine `AuthRequired` URL.
    #[serde(with = "crate::serde_util::sign_in_url_opt")]
    #[ts(as = "Option<String>")]
    #[schemars(
        with = "crate::serde_util::Nullable<String>",
        length(min = 1, max = 16384),
        regex(
            pattern = r"^[Hh][Tt][Tt][Pp][Ss]?://(?:[\s\S]*[^\t\n\v\f\r \u00a0\u1680\u2000-\u200a\u2028\u2029\u202f\u205f\u3000\ufeff])?$"
        )
    )]
    pub authorization_url: Option<String>,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<String>")]
    pub expires_at: Option<String>,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<String>")]
    pub message: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub methods: Option<Vec<ProviderAuthMethod>>,
    #[serde(
        default,
        deserialize_with = "crate::serde_util::present_nullable",
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional)]
    #[schemars(with = "Option<ProviderAuthInteraction>")]
    pub interaction: Option<Option<ProviderAuthInteraction>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub credential_owner: Option<CredentialOwner>,
    /// Stamped by the home host when relaying a remote provider's loopback OAuth flow.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub loopback_relay: Option<ProviderLoopbackRelayState>,
    /// Why a finished sign-in was refused, for a reason a client can act on. Absent for every other state;
    /// message says the same in words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub failure: Option<ProviderAuthFailure>,
}

/// v1 `ProviderInstallState` (`provider_install_*` results).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProviderInstallState {
    pub driver: String,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<String>")]
    pub operation_id: Option<String>,
    pub phase: ProviderInstallPhase,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub downloaded_bytes: u64,
    #[serde(with = "crate::serde_util::safe_u64_opt")]
    #[ts(as = "Option<u64>")]
    #[schemars(with = "crate::serde_util::Nullable<u64>")]
    pub total_bytes: Option<u64>,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<String>")]
    pub version: Option<String>,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<String>")]
    pub installed_version: Option<String>,
    #[serde(
        default,
        deserialize_with = "crate::serde_util::present_nullable",
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional)]
    #[schemars(with = "Option<String>")]
    pub executable_path: Option<Option<String>>,
    #[serde(
        default,
        deserialize_with = "crate::serde_util::present_nullable",
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional)]
    #[schemars(with = "Option<ProviderInstallSource>")]
    pub source: Option<Option<ProviderInstallSource>>,
    pub can_remove: bool,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<String>")]
    pub message: Option<String>,
}

/// v1 `AcpRegistrySearchAgent`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AcpRegistrySearchAgent {
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: String,
    pub authors: Vec<String>,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<String>")]
    pub license: Option<String>,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<String>")]
    pub website: Option<String>,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<String>")]
    pub repository: Option<String>,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<String>")]
    pub icon: Option<String>,
    pub distribution: AcpRegistryDistribution,
    pub integrity: AcpRegistryIntegrity,
}

/// v1 `AcpRegistrySearchResult` (`search_acp_registry`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AcpRegistrySearchResult {
    pub agents: Vec<AcpRegistrySearchAgent>,
}

/// v1 `AcpRegistryPrepareResult` (`prepare_acp_registry_agent`); `prepared` is always `true`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AcpRegistryPrepareResult {
    pub agent_id: String,
    pub version: String,
    pub distribution: AcpRegistryDistribution,
    #[serde(
        deserialize_with = "deserialize_true",
        serialize_with = "serialize_true"
    )]
    #[ts(type = "true")]
    #[schemars(schema_with = "true_schema")]
    pub prepared: bool,
}

/// v1 `AcpRegistryManagedBinaryUninstallResult` (`uninstall_acp_registry_managed_binary`): whether the
/// agent's downloaded binary was removed (`false` when an instance still uses it or it was just prepared).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AcpRegistryManagedBinaryUninstallResult {
    pub agent_id: String,
    pub removed: bool,
}

/// v1 `AcpRegistrySession` (`acpRegistry.ts:146-154`): one session an ACP agent keeps, as
/// `list_acp_registry_sessions` lists it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AcpRegistrySession {
    #[schemars(length(min = 1, max = 1024))]
    pub session_id: String,
    #[schemars(length(min = 1, max = 4096))]
    pub cwd: String,
    #[schemars(length(max = 32))]
    pub additional_directories: Vec<String>,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<String>")]
    pub title: Option<String>,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<String>")]
    pub updated_at: Option<String>,
    /// The GOAT thread this session was imported into (v1); GOAT 2 does not import yet: null.
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<String>")]
    pub imported_thread_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub native_history_pending: Option<bool>,
}

/// v1 `AcpRegistryListSessionsResult` (`acpRegistry.ts:171-179`, `list_acp_registry_sessions`): at
/// most 256 sessions; `nextCursor` (an agent cursor or a host continuation token, `""` included)
/// asks for the next page, null when there is none.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AcpRegistryListSessionsResult {
    #[schemars(length(max = 256))]
    pub sessions: Vec<AcpRegistrySession>,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<String>")]
    pub next_cursor: Option<String>,
    pub can_load: bool,
    pub can_resume: bool,
    pub can_delete: bool,
}

/// `set_provider_instance.config`: driver settings merged key by key into the instance's stored
/// config (v1 `ProviderUpdateInput.config`); `null` removes a key. Keys a GOAT 2 driver honours
/// (for example Codex `binaryPath`, `homePath`, `shadowHomePath`, `launchArgs`) are validated by the
/// host per driver. Values can be home paths: `Debug` prints keys only, and the host never logs them
/// or puts them on the providers frame (`ServerProviderEntry.config` lists key names only).
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(transparent)]
pub struct ProviderConfigPatch(
    #[serde(with = "crate::serde_util::provider_config")]
    #[ts(as = "std::collections::BTreeMap<String, Option<String>>")]
    #[schemars(schema_with = "config_patch_schema")]
    pub std::collections::BTreeMap<String, Option<String>>,
);

impl ProviderConfigPatch {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl std::fmt::Debug for ProviderConfigPatch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_map()
            .entries(
                self.0
                    .iter()
                    .map(|(k, v)| (k, if v.is_some() { "<set>" } else { "<remove>" })),
            )
            .finish()
    }
}

fn config_patch_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
    schemars::json_schema!({"type": "object", "maxProperties": 32,
        "propertyNames": {"type": "string", "minLength": 1, "maxLength": 128, "pattern": r"\S"},
        "additionalProperties": {"type": ["string", "null"], "maxLength": 4096}})
}

/// One `set_provider_instance.environment` entry (v1 `EnvironmentPatch`,
/// providerManagement.ts:33-43): sets or (with `value: null`) removes one variable for the
/// instance's provider process. Values are write-only secrets: never returned
/// (`ServerProviderEntry.environment` lists names only), logged, persisted in goat.jsonl or shown
/// by `Debug`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProviderEnvironmentPatch {
    #[serde(with = "crate::serde_util::provider_env_name")]
    #[ts(as = "String")]
    #[schemars(
        with = "String",
        length(min = 1, max = 128),
        regex(
            pattern = r"^[\t\n\v\f\r \u00a0\u1680\u2000-\u200a\u2028\u2029\u202f\u205f\u3000\ufeff]*[A-Za-z_][A-Za-z0-9_]*[\t\n\v\f\r \u00a0\u1680\u2000-\u200a\u2028\u2029\u202f\u205f\u3000\ufeff]*$"
        )
    )]
    pub name: String,
    #[serde(with = "crate::serde_util::provider_env_value")]
    #[ts(as = "Option<String>")]
    #[schemars(with = "crate::serde_util::Nullable<String>", length(max = 16384))]
    pub value: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub sensitive: Option<bool>,
}

impl std::fmt::Debug for ProviderEnvironmentPatch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProviderEnvironmentPatch")
            .field("name", &self.name)
            .field(
                "value",
                &if self.value.is_some() {
                    "<redacted>"
                } else {
                    "<remove>"
                },
            )
            .field("sensitive", &self.sensitive)
            .finish()
    }
}

fn set_names_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
    schemars::json_schema!({"type": "array", "maxItems": 32,
        "items": {"type": "string", "minLength": 1, "maxLength": 128, "pattern": r"\S"}})
}

/// Per-provider Code Mode setting (`goat_run`, D-2026-12-01-R).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ProviderCodeMode {
    #[default]
    Auto,
    Off,
}

/// v1 provider skill metadata.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ServerProviderSkill {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub description: Option<String>,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub scope: Option<String>,
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub display_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub short_description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub user_invocation_only: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub user_invocable: Option<bool>,
    /// Origin root category, as in `GlobalSkillEntry.source`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub source: Option<crate::SkillSource>,
    /// Canonical harness identifier, as in `GlobalSkillEntry.harness_id`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub harness_id: Option<String>,
    /// Other sources that provided the same skill.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub also_in: Option<Vec<crate::SkillSource>>,
    /// Other harness identifiers that provided the same skill.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub also_in_harnesses: Option<Vec<String>>,
    /// Name of the plugin that ships the skill.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub plugin_name: Option<String>,
    /// Additional searchable identifiers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub aliases: Option<Vec<String>>,
}

/// Inventories observed for a provider instance in a working directory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ServerProviderWorkspaceSnapshot {
    pub cwd: String,
    pub checked_at: String,
    pub slash_commands: Vec<crate::ServerProviderSlashCommand>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub slash_commands_pending: Option<bool>,
    pub skills: Vec<ServerProviderSkill>,
}

/// One row of the `providers` frame: the v1 `ServerProvider` fields the UI needs, with the probe result
/// and any running sign-in or install flow.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProviderPlanMode {
    pub supported: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub reason: Option<String>,
}

impl ProviderPlanMode {
    fn is_unspecified(&self) -> bool {
        !self.supported && self.reason.is_none()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ServerProviderEntry {
    #[serde(default, skip_serializing_if = "ProviderPlanMode::is_unspecified")]
    #[ts(optional, as = "Option<ProviderPlanMode>")]
    pub plan_mode: ProviderPlanMode,
    #[serde(default)]
    #[ts(optional, as = "Option<bool>")]
    pub show_interaction_mode_toggle: bool,
    pub instance_id: ProviderInstanceId,
    pub driver: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub display_name: Option<String>,
    /// What to call the account while the person gave it no name (`displayName` always wins): its masked
    /// address (`b•••@example.com`), else its organization or plan. The host reads it from the account's own
    /// sign-in and never stores it, so a client must not send it back as `displayName`. Absent while the
    /// account is signed out, when its provider has only one account, for registry agents and on older hosts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub account_name: Option<String>,
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub acp_agent_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub setup: Option<ProviderSetup>,
    pub capabilities: ProviderCapabilities,
    /// Unified capability & login-readiness summary derived from capabilities and probe state.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub capability_manifest: Option<crate::capabilities::ProviderCapabilityManifest>,
    pub probe: ProviderProbeResult,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub workspace_snapshots: Option<Vec<ServerProviderWorkspaceSnapshot>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub catalog_digest: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub auth_flow: Option<ProviderAuthState>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub install: Option<ProviderInstallState>,
    /// Wire-only latest engine-reported usage for this instance, never persisted; absent until an
    /// engine reports (EngineEvent::ProviderUsage; drivers that never report leave it absent), and
    /// absent again after a settings write, sign-in or sign-out until the next report (the host
    /// forgets it whenever the instance's account may have changed). The
    /// host keeps the latest snapshot per account in memory and serves it here with account_id
    /// cleared (goat2 d85eb094216). The host publishes the entire providers frame on changes;
    /// account identifiers stay off the wire.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional, as = "Option<crate::usage_schema::ProviderWireUsage>")]
    #[schemars(with = "crate::usage_schema::ProviderWireUsage")]
    pub usage: Option<crate::usage::ProviderWireUsage>,
    /// Names of the config keys set on this instance (see `ProviderConfigPatch`), never values.
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        with = "crate::serde_util::provider_set_names"
    )]
    #[ts(optional, as = "Option<Vec<String>>")]
    #[schemars(schema_with = "set_names_schema")]
    pub config: Vec<String>,
    /// Names of the environment variables set for this instance, never values.
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        with = "crate::serde_util::provider_set_names"
    )]
    #[ts(optional, as = "Option<Vec<String>>")]
    #[schemars(schema_with = "set_names_schema")]
    pub environment: Vec<String>,
    /// Code Mode preference for this provider instance (`auto` or `off`); absent means `auto`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub code_mode: Option<ProviderCodeMode>,
    /// Human-readable status note for Code Mode (e.g. `"Native Code Mode active"` or `"Auto (currently Off: ...)"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub code_mode_note: Option<String>,
    /// The saved Claude `autoCompactWindow` in tokens (100,000 to 1,000,000), so a settings control can show which
    /// one is set. Absent when none is saved (Claude's own default), for other drivers, and on an older host, which
    /// only lists the key in `config`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub auto_compact_window: Option<u32>,
    /// Aside only: the person lets Aside's one goat2 MCP server act as the GOAT thread whose turn is running. Absent
    /// when it is off, for other drivers and on an older host.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(optional, as = "Option<bool>")]
    pub share_active_thread_mcp: bool,
    /// Whether this account can take work and, if not, why and until when. Absent while the account is open
    /// with nothing to say, on an older host, and before the first check.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub account_health: Option<crate::ProviderAccountHealth>,
}

fn deserialize_true<'de, D: serde::Deserializer<'de>>(d: D) -> Result<bool, D::Error> {
    use serde::de::Error;
    if bool::deserialize(d)? {
        Ok(true)
    } else {
        Err(D::Error::custom("prepared must be true"))
    }
}
fn serialize_true<S: serde::Serializer>(v: &bool, s: S) -> Result<S::Ok, S::Error> {
    use serde::ser::Error;
    if *v {
        s.serialize_bool(true)
    } else {
        Err(S::Error::custom("prepared must be true"))
    }
}
fn true_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
    schemars::json_schema!({ "const": true })
}
