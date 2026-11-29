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

/// What `EngineFactory::probe()` returns: the v1 `ServerProvider` fields a probe can know
/// (install, version, auth, models). The host adds instance identity and settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProviderProbeResult {
    /// Resolved program and other installations, when discovered.
    #[serde(
        default,
        deserialize_with = "crate::serde_util::present_nonnull",
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional)]
    #[schemars(with = "ProviderProgram")]
    pub program: Option<ProviderProgram>,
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
}

// The wire limits count UTF-16 code units, like the v1 JavaScript schemas.
// Nullable advisory strings are normalized using ECMAScript trim before validation. JSON Schema
// cannot express normalization or UTF-16 lengths: its length constraints count Unicode code points
// in the raw input, so serde remains authoritative for these bounds and transformed values.
#[allow(dead_code)]
pub(crate) mod program_wire {
    use serde::{Deserialize, Deserializer, Serialize, Serializer, de, ser};

    pub fn bounded_open_enum_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({"type": "string", "minLength": 1, "maxLength": 128})
    }

    fn valid(s: &str, max: usize, nonempty: bool) -> bool {
        s.encode_utf16().count() <= max && (!nonempty || !s.is_empty())
    }
    macro_rules! strings {
        ($name:ident, $optional:ident, $nullable:ident, $max:expr, $nonempty:expr) => {
            pub mod $name {
                use super::*;
                pub fn serialize<S: Serializer>(v: &String, s: S) -> Result<S::Ok, S::Error> {
                    if !valid(v, $max, $nonempty) {
                        return Err(ser::Error::custom("invalid bounded string"));
                    }
                    v.serialize(s)
                }
                pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
                    let v = String::deserialize(d)?;
                    if !valid(&v, $max, $nonempty) {
                        return Err(de::Error::custom("invalid bounded string"));
                    }
                    Ok(v)
                }
            }
            pub mod $optional {
                use super::*;
                pub fn serialize<S: Serializer>(
                    v: &Option<String>,
                    s: S,
                ) -> Result<S::Ok, S::Error> {
                    match v {
                        Some(v) => super::$name::serialize(v, s),
                        None => s.serialize_none(),
                    }
                }
                pub fn deserialize<'de, D: Deserializer<'de>>(
                    d: D,
                ) -> Result<Option<String>, D::Error> {
                    super::$name::deserialize(d).map(Some)
                }
            }
            pub mod $nullable {
                use super::*;
                pub fn serialize<S: Serializer>(
                    v: &Option<String>,
                    s: S,
                ) -> Result<S::Ok, S::Error> {
                    match v {
                        Some(v) => {
                            let trimmed =
                                v.trim_matches(crate::serde_util::is_ecmascript_whitespace);
                            if !valid(trimmed, $max, $nonempty) {
                                return Err(ser::Error::custom("invalid bounded string"));
                            }
                            s.serialize_str(trimmed)
                        }
                        None => s.serialize_none(),
                    }
                }
                pub fn deserialize<'de, D: Deserializer<'de>>(
                    d: D,
                ) -> Result<Option<String>, D::Error> {
                    let v = Option::<String>::deserialize(d)?.map(|v| {
                        v.trim_matches(crate::serde_util::is_ecmascript_whitespace)
                            .to_owned()
                    });
                    if v.as_ref().is_some_and(|v| !valid(v, $max, $nonempty)) {
                        return Err(de::Error::custom("invalid bounded string"));
                    }
                    Ok(v)
                }
            }
        };
    }
    strings!(path, path_opt, path_nullable, 4096, true);
    strings!(version, version_opt, version_nullable, 128, true);
    strings!(label, label_opt, label_nullable, 200, true);
    strings!(message, message_opt, message_nullable, 2000, true);
    strings!(output, output_opt, output_nullable, 10000, false);
    pub mod open_string {
        use super::*;
        pub fn serialize<S: Serializer, T: Serialize>(v: &T, s: S) -> Result<S::Ok, S::Error> {
            let value = serde_json::to_value(v).map_err(ser::Error::custom)?;
            let text = value
                .as_str()
                .ok_or_else(|| ser::Error::custom("invalid enum"))?;
            if !valid(text, 128, true) {
                return Err(ser::Error::custom("invalid enum"));
            }
            s.serialize_str(text)
        }
        pub fn deserialize<'de, D: Deserializer<'de>, T: serde::de::DeserializeOwned>(
            d: D,
        ) -> Result<T, D::Error> {
            let value = String::deserialize(d)?;
            if !valid(&value, 128, true) {
                return Err(de::Error::custom("invalid enum"));
            }
            serde_json::from_value(value.into()).map_err(de::Error::custom)
        }
    }
    pub mod open_optional {
        use super::*;
        pub fn serialize<S: Serializer, T: Serialize>(
            v: &Option<T>,
            s: S,
        ) -> Result<S::Ok, S::Error> {
            match v {
                Some(v) => super::open_string::serialize(v, s),
                None => s.serialize_none(),
            }
        }
        pub fn deserialize<'de, D: Deserializer<'de>, T: serde::de::DeserializeOwned>(
            d: D,
        ) -> Result<Option<T>, D::Error> {
            super::open_string::deserialize(d).map(Some)
        }
    }
    pub mod others {
        use super::*;
        pub fn serialize<S: Serializer>(
            v: &Vec<super::super::ProviderOtherInstall>,
            s: S,
        ) -> Result<S::Ok, S::Error> {
            if v.len() > 16 {
                return Err(ser::Error::custom("too many other programs"));
            }
            v.serialize(s)
        }
        pub fn deserialize<'de, D: Deserializer<'de>>(
            d: D,
        ) -> Result<Vec<super::super::ProviderOtherInstall>, D::Error> {
            let v = Vec::deserialize(d)?;
            if v.len() > 16 {
                return Err(de::Error::custom("too many other programs"));
            }
            Ok(v)
        }
    }
}

crate::open_enum! {
    /// How the selected program was resolved.
    pub enum ProviderProgramSource { Path => "path", Configured => "configured", Env => "env", }
}
crate::open_enum! {
    /// Where an alternative program was found.
    pub enum ProviderProgramOrigin { Path => "path", ChatgptApp => "chatgptApp", CodexPackages => "codexPackages", }
}
crate::open_enum! {
    /// Installation tool responsible for the selected program.
    pub enum ProviderInstallTool {
        VitePlus => "vitePlus", Npm => "npm", Pnpm => "pnpm", Bun => "bun", Yarn => "yarn",
        Volta => "volta", Homebrew => "homebrew", HomebrewCask => "homebrewCask",
        CodexStandalone => "codexStandalone", ClaudeNative => "claudeNative", OpenCodeNative => "opencodeNative",
        MacPorts => "macports", Nix => "nix", Mise => "mise", Unclassified => "unknown",
    }
}

/// The installation mechanism and its user-facing update command.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProviderInstall {
    #[serde(with = "program_wire::open_string")]
    #[ts(as = "ProviderInstallTool")]
    #[schemars(schema_with = "crate::probe::program_wire::bounded_open_enum_schema")]
    pub tool: ProviderInstallTool,
    #[serde(with = "program_wire::label")]
    #[ts(as = "String")]
    #[schemars(with = "String", length(min = 1, max = 200))]
    pub label: String,
    #[serde(
        default,
        with = "program_wire::path_opt",
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional, as = "Option<String>")]
    #[schemars(with = "String", length(min = 1, max = 4096))]
    pub update_command: Option<String>,
    pub can_update: bool,
}

/// An installation found but not selected for launches.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProviderOtherInstall {
    #[serde(with = "program_wire::path")]
    #[ts(as = "String")]
    #[schemars(with = "String", length(min = 1, max = 4096))]
    pub path: String,
    #[serde(
        default,
        with = "program_wire::path_opt",
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional, as = "Option<String>")]
    #[schemars(with = "String", length(min = 1, max = 4096))]
    pub real_path: Option<String>,
    #[serde(
        default,
        with = "program_wire::version_opt",
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional, as = "Option<String>")]
    #[schemars(with = "String", length(min = 1, max = 128))]
    pub version: Option<String>,
    #[serde(with = "program_wire::open_string")]
    #[ts(as = "ProviderProgramOrigin")]
    #[schemars(schema_with = "crate::probe::program_wire::bounded_open_enum_schema")]
    pub origin: ProviderProgramOrigin,
}

/// Program selected for provider launches and alternative installations.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProviderProgram {
    #[serde(with = "program_wire::path")]
    #[ts(as = "String")]
    #[schemars(with = "String", length(min = 1, max = 4096))]
    pub path: String,
    #[serde(
        default,
        with = "program_wire::path_opt",
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional, as = "Option<String>")]
    #[schemars(with = "String", length(min = 1, max = 4096))]
    pub real_path: Option<String>,
    #[serde(
        default,
        with = "program_wire::version_opt",
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional, as = "Option<String>")]
    #[schemars(with = "String", length(min = 1, max = 128))]
    pub version: Option<String>,
    #[serde(with = "program_wire::open_string")]
    #[ts(as = "ProviderProgramSource")]
    #[schemars(schema_with = "crate::probe::program_wire::bounded_open_enum_schema")]
    pub source: ProviderProgramSource,
    #[serde(
        default,
        deserialize_with = "crate::serde_util::present_nonnull",
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional)]
    #[schemars(with = "ProviderInstall")]
    pub install: Option<ProviderInstall>,
    #[serde(with = "program_wire::others")]
    #[ts(as = "Vec<ProviderOtherInstall>")]
    #[schemars(with = "Vec<ProviderOtherInstall>", length(max = 16))]
    pub others: Vec<ProviderOtherInstall>,
}
