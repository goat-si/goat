//! The Codex app-server answers the probe reads, checked against the pinned Codex schema.

use super::*;

pub(super) enum RateLimitsReadError {
    TimedOut,
    Failed,
}

/// v1 `CodexAppServerProviderSnapshot`, the parts GOAT 2 reports.
pub(super) struct Snapshot {
    pub(super) version: Option<String>,
    pub(super) account: AccountResponse,
    /// v1 `effectiveBaseUrl`: the endpoint the config Codex read for the cwd selects.
    pub(super) effective_base_url: Option<String>,
    /// Whether the cwd route config already selects a non-OpenAI endpoint/provider.
    pub(super) non_openai_route: bool,
    /// None when the catalog did not arrive within the discovery deadline.
    pub(super) models: Option<Vec<ServerProviderModel>>,
    /// Model slugs that Codex marked `hidden: true` in `model/list`.
    pub(super) hidden_models: std::collections::HashSet<String>,
    pub(super) skills: Option<Vec<goat2_contracts::ServerProviderSkill>>,
    pub(super) skills_failed: bool,
    /// `config/read` `config` (no cwd); None when unread.
    pub(super) config: Option<Value>,
    /// `account/rateLimits/read` answer and answer timestamp (ms) for native-OpenAI ChatGPT
    /// accounts; `None` when unread.
    pub(super) rate_limits:
        Option<Result<(goat2_usage::codex::usage::RateLimitsRead, i64), RateLimitsReadError>>,
}

/// A JSON object decoded as `T`. serde lets a JSON array fill a struct by position (and an
/// internally tagged enum with its tag first); the pinned schema and v1's `Schema.Struct` accept
/// only objects, so every struct the probe checks is read through this.
pub(super) struct Obj<T>(pub(super) T);

impl<'de, T: serde::de::DeserializeOwned> Deserialize<'de> for Obj<T> {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = Value::deserialize(deserializer)?;
        if !value.is_object() {
            return Err(serde::de::Error::custom("expected an object"));
        }
        serde_json::from_value(value)
            .map(Obj)
            .map_err(serde::de::Error::custom)
    }
}

/// Whether `value` is an object that decodes as `T` (see `Obj`).
pub(super) fn decodes_as<T: serde::de::DeserializeOwned>(
    value: &Value,
) -> Result<(), serde_json::Error> {
    serde_json::from_value::<Obj<T>>(value.clone()).map(|_| ())
}

/// The pinned `InitializeResponse` (schema/codex-0.180.0/v1/InitializeResponse.json): v1 decodes every
/// client response with Codex's schema (packages/effect-codex-app-server/src/client.ts:276-288),
/// so a missing required field fails the probe.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub(super) struct InitializeResponse {
    pub(super) user_agent: String,
    pub(super) codex_home: String,
    pub(super) platform_family: String,
    pub(super) platform_os: String,
}

/// `account/read` as the probe reads it, after `AccountResponseShape` accepted the answer.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct AccountResponse {
    #[serde(default)]
    pub(super) account: Option<Value>,
    pub(super) requires_openai_auth: bool,
}

/// `account/read` checked by the pinned `GetAccountResponse` (schema/codex-0.180.0/v2/
/// GetAccountResponse.json) for what the probe reads, as v1 decodes it (packages/effect-codex-app-server/
/// src/client.ts:276-288): `requiresOpenaiAuth` required, `account` null or one of the tagged variants,
/// a ChatGPT account with `email` present (may be null) and a string `planType`. Written difference
/// (owner decision): any `planType` string and unchecked workspace fields, as v1's older decoder; the
/// 0.167.0 `gcp` account, which v1's decoder predates, is accepted. Unknown fields are tolerated.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub(super) struct AccountResponseShape {
    account: Option<Obj<AccountShape>>,
    requires_openai_auth: bool,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
#[allow(dead_code)]
pub(super) enum AccountShape {
    ApiKey {},
    #[serde(rename_all = "camelCase")]
    Chatgpt {
        /// Required, may be null.
        #[serde(deserialize_with = "present_nullable")]
        email: Option<String>,
        plan_type: String,
    },
    #[serde(rename_all = "camelCase")]
    AmazonBedrock {
        #[serde(default)]
        uses_codex_managed_credentials: bool,
    },
    Gcp {},
}

/// A required field whose value may be `null` (absent is an error, unlike a plain `Option`).
pub(super) fn present_nullable<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer)
}

/// `config/read` checked by the pinned `ConfigReadResponse` (schema/codex-0.180.0/v2/
/// ConfigReadResponse.json) for its required fields (`config` object, `origins` with each layer's `name`
/// and `version`) and the typed config fields the probe reads (`model_provider`, `service_tier`). An
/// answer that fails counts as an unread config, as v1's failed decode does. Written difference
/// (owner decision): config fields the probe never reads are not type-checked, so a mistyped
/// unrelated field cannot change the sign-in state. `openai_base_url`, `model_providers` and `features`
/// are not in the pinned schema; v1 reads them leniently and so does the route code.
#[derive(Deserialize)]
#[allow(dead_code)]
pub(super) struct ConfigReadShape {
    config: Obj<ConfigShape>,
    origins: std::collections::HashMap<String, Obj<ConfigLayerMetadataShape>>,
}

#[derive(Deserialize)]
#[allow(dead_code)]
pub(super) struct ConfigShape {
    model_provider: Option<String>,
    service_tier: Option<String>,
}

#[derive(Deserialize)]
#[allow(dead_code)]
pub(super) struct ConfigLayerMetadataShape {
    name: Obj<ConfigLayerSourceShape>,
    version: String,
}

/// The pinned `ConfigLayerSource` variants and their required fields.
#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
#[allow(dead_code)]
pub(super) enum ConfigLayerSourceShape {
    PackagedDefaults {
        file: String,
    },
    Mdm {
        domain: String,
        key: String,
    },
    System {
        file: String,
    },
    EnterpriseManaged {
        id: String,
        name: String,
    },
    User {
        file: String,
        #[serde(default)]
        profile: Option<String>,
    },
    #[serde(rename_all = "camelCase")]
    Project {
        dot_codex_folder: String,
    },
    SessionFlags {},
    LegacyManagedConfigTomlFromFile {
        file: String,
    },
    LegacyManagedConfigTomlFromMdm {},
}

/// The `config` of a `config/read` answer that matches `ConfigReadShape`; `None` otherwise.
pub(super) fn read_config(answer: Value) -> Option<Value> {
    if !answer.get("config").is_some_and(Value::is_object)
        || !answer.get("origins").is_some_and(Value::is_object)
    {
        return None;
    }
    decodes_as::<ConfigReadShape>(&answer).ok()?;
    answer.get("config").cloned()
}

impl AccountResponse {
    pub(super) fn account_type(&self) -> Option<&str> {
        self.account.as_ref()?.get("type")?.as_str()
    }
}
