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

/// Explicit 5-state login/availability classification for UI & MCP consumers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ProviderLoginState {
    SignedIn,
    ApiKey,
    LoggedOut,
    NotInstalled,
    Error,
}

/// How an authenticated provider obtains credentials.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ProviderAuthSource {
    SubscriptionOauth,
    ByokApiKey,
    CloudIam,
    EnterpriseGateway,
    LocalOffline,
}

/// Provenance of a probe's model catalog.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CatalogFreshness {
    Live,
    Cached,
    CuratedFallback,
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
    /// Explicit 5-state login/availability classification.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub login_state: Option<ProviderLoginState>,
    /// Credential source when authenticated.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub source: Option<ProviderAuthSource>,
    /// Subscription or billing tier label (e.g. "Pro", "Max", "Ultra", "API Key").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub plan_tier: Option<String>,
    /// True when the account is signed in but requires a paid or higher plan tier.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub plan_required: Option<bool>,
    /// True when stored credentials expired and require re-authentication.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub expired: Option<bool>,
    /// Whether an engine with several model providers can reach a Google model API. False only when
    /// its complete provider list has none; absent when unknown or not applicable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub uses_gemini_api: Option<bool>,
    /// True when every Google model comes from the engine's built-in Google provider at Google's own
    /// address and no config file holds its key, so the key is a stored or environment one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub uses_stored_gemini_key: Option<bool>,
}

impl ServerProviderAuth {
    pub fn with_status(status: ServerProviderAuthStatus) -> Self {
        Self {
            status,
            auth_type: None,
            label: None,
            email: None,
            action: None,
            can_logout: None,
            subscription_sharing: None,
            profile_id: None,
            workspace_id: None,
            endpoint: None,
            login_state: None,
            source: None,
            plan_tier: None,
            plan_required: None,
            expired: None,
            uses_gemini_api: None,
            uses_stored_gemini_key: None,
        }
    }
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

#[test]
fn native_audio_limits_round_trip() {
    let data = serde_json::json!({"audioInput":{"maxBytes":10,"maxTotalBytes":20,"mimeTypes":["audio/wav"]}});
    let caps: ModelCapabilities = serde_json::from_value(data.clone()).unwrap();
    assert_eq!(serde_json::to_value(caps).unwrap(), data);
}

/// Native audio limits for this model on its active runtime.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AudioInputCapabilities {
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(type = "number")]
    #[schemars(with = "u64")]
    pub max_bytes: u64,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(type = "number")]
    #[schemars(with = "u64")]
    pub max_total_bytes: u64,
    pub mime_types: Vec<String>,
}

/// Native video input support advertised by a model on its active runtime.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct VideoInputCapabilities {
    /// Maximum raw byte size of one video attachment sent natively to the model.
    #[ts(type = "number")]
    pub max_bytes: u64,
    /// Maximum cumulative inline media bytes per turn when video attachments are included.
    #[ts(type = "number")]
    pub max_total_bytes: u64,
    /// Canonical MIME types the runtime sends natively for this model.
    pub mime_types: Vec<String>,
}

/// Multimodal inputs supported by a model.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ModelInputModalities {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub image: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub audio: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub pdf: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub video: Option<bool>,
}

impl ModelInputModalities {
    pub fn is_empty(&self) -> bool {
        self.image.is_none() && self.audio.is_none() && self.pdf.is_none() && self.video.is_none()
    }
}

/// Output modalities supported by a model.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ModelOutputModalities {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub text: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub image_gen: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub image_edit: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub video_gen: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub video_edit: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub audio_realtime: Option<bool>,
}

impl ModelOutputModalities {
    pub fn is_empty(&self) -> bool {
        self.text.is_none()
            && self.image_gen.is_none()
            && self.image_edit.is_none()
            && self.video_gen.is_none()
            && self.video_edit.is_none()
            && self.audio_realtime.is_none()
    }
}

/// v1 `ModelCapabilities`, extended additively with context, multimodal, reasoning, and lifecycle metadata.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ModelCapabilities {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub option_descriptors: Option<Vec<ProviderOptionDescriptor>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub video_input: Option<VideoInputCapabilities>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub audio_input: Option<AudioInputCapabilities>,
    /// Maximum context window in tokens, when known.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::serde_util::safe_u64_opt"
    )]
    #[ts(optional, type = "number")]
    #[schemars(with = "Option<u64>")]
    pub context_window_tokens: Option<u64>,
    /// Maximum output tokens per turn, when known.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::serde_util::safe_u64_opt"
    )]
    #[ts(optional, type = "number")]
    #[schemars(with = "Option<u64>")]
    pub max_output_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub input_modalities: Option<ModelInputModalities>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub output_modalities: Option<ModelOutputModalities>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub supports_reasoning: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub supports_adaptive_thinking: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub supports_fast_mode: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub supports_web_search: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub supports_multi_agent: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub retirement_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub upgrade_target_slug: Option<String>,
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

/// One provider slash command, as advertised by v1 `ServerProvider`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ServerProviderSlashCommandInput {
    pub hint: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ServerProviderSlashCommand {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub input: Option<ServerProviderSlashCommandInput>,
}

/// Connected upstream provider/account source advertised by a multi-provider runtime (e.g. Aside).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProviderModelSource {
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub remaining_percent: Option<u8>,
    pub available: bool,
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
    /// Connected upstream model sources grouping `models` within a single instance (e.g. Aside).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub provider_sources: Option<Vec<ProviderModelSource>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub slash_commands: Option<Vec<ServerProviderSlashCommand>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub skills: Option<Vec<crate::ServerProviderSkill>>,
    /// RFC 3339 UTC timestamp of this probe.
    pub checked_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub message: Option<String>,
    /// Provenance of `models` (live probe, disk cache, or bundled fallback).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub catalog_freshness: Option<CatalogFreshness>,
    /// RFC 3339 UTC timestamp when `models` were last fetched live.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub catalog_fetched_at: Option<String>,
}

#[cfg(test)]
mod slash_command_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn absent_empty_and_advertised_commands_round_trip() {
        let base = json!({"installed":true,"version":null,"status":"ready",
            "auth":{"status":"unknown"},"models":[],"checkedAt":"2026-01-01T00:00:00Z"});
        let empty: ProviderProbeResult = serde_json::from_value(base.clone()).unwrap();
        assert!(empty.slash_commands.is_none());
        assert!(
            serde_json::to_value(&empty)
                .unwrap()
                .get("slashCommands")
                .is_none()
        );
        let mut advertised = base;
        advertised["slashCommands"] = json!([{"name":"compact","input":{"hint":"notes"}}]);
        let parsed: ProviderProbeResult = serde_json::from_value(advertised).unwrap();
        assert_eq!(
            parsed.slash_commands.as_ref().unwrap()[0]
                .input
                .as_ref()
                .unwrap()
                .hint,
            "notes"
        );
        assert_eq!(
            serde_json::to_value(parsed).unwrap()["slashCommands"][0]["name"],
            "compact"
        );
    }
}
