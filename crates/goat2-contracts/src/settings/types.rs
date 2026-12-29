//! Supporting value types for [super::HostSettings].

use std::collections::BTreeSet;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// One starred model of the model picker (v1 `ModelFavorite`, packages/contracts/src/settings.ts:242).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ModelFavorite {
    /// Provider instance id (v1 `ProviderInstanceId` slug: a letter, then letters, digits, `_` or
    /// `-`, at most 64 characters).
    #[schemars(length(min = 1, max = 64))]
    pub provider: String,
    /// The provider's model id: trimmed, non-empty, no control characters, at most
    /// [MAX_MODEL_FAVORITE_MODEL_CHARS] characters.
    #[schemars(length(min = 1, max = 256))]
    pub model: String,
}

/// One star (`favorite: true`) or unstar (`false`) in `update_settings.setModelFavorites` (v1
/// `setModelFavorites`, packages/shared/src/serverSettings.ts:416-431): a star adds the model at the
/// end unless it is already listed, an unstar removes it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ModelFavoriteChange {
    /// See [ModelFavorite::provider].
    #[schemars(length(min = 1, max = 64))]
    pub provider: String,
    /// See [ModelFavorite::model].
    #[schemars(length(min = 1, max = 256))]
    pub model: String,
    /// Whether the model is starred after this change.
    pub favorite: bool,
}

/// When the bot name badge is shown beside the agent cursor.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum CursorNameLabel {
    /// Show the name badge only when multiple bots are active or waiting for user input.
    #[default]
    Minimal,
    /// Always show the name badge beside the agent cursor.
    Always,
}

/// Source-control writing style (v1 settings.ts:887-902).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SourceControlWritingStyle {
    #[default]
    RepoConventions,
    ConventionalCommits,
    Custom,
}

/// What a watched pull request event does to its thread (v1 settings.ts:907-948).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PullRequestWatchWakeMode {
    #[default]
    React,
    KeepAsContext,
    Ignore,
}

/// Per-event watch policy. Defaults preserve the existing watch behavior.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PullRequestWatchPolicy {
    #[serde(default)]
    pub checks_failed: PullRequestWatchWakeMode,
    #[serde(default)]
    pub checks_passed: PullRequestWatchWakeMode,
    #[serde(default)]
    pub human_remarks: PullRequestWatchWakeMode,
    #[serde(default = "watch_ignore")]
    pub bot_remarks: PullRequestWatchWakeMode,
    #[serde(default, deserialize_with = "watch_bot_logins")]
    #[schemars(length(max = 100))]
    pub allowed_bot_logins: Vec<String>,
    #[serde(default)]
    pub conflicts: PullRequestWatchWakeMode,
    #[serde(default = "watch_idle_default", deserialize_with = "watch_idle")]
    #[schemars(range(min = 1, max = 90))]
    pub conflict_max_idle_days: Option<u8>,
}
fn watch_ignore() -> PullRequestWatchWakeMode {
    PullRequestWatchWakeMode::Ignore
}
fn watch_idle_default() -> Option<u8> {
    Some(3)
}
fn watch_idle<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<u8>, D::Error> {
    let value = Option::<u8>::deserialize(d)?;
    if value.is_some_and(|n| !(1..=90).contains(&n)) {
        return Err(serde::de::Error::custom(
            "watch idle days must be between 1 and 90",
        ));
    }
    Ok(value)
}
fn watch_bot_logins<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
    let values = Vec::<String>::deserialize(d)?;
    if values.len() > 100
        || values
            .iter()
            .any(|v| v.trim().is_empty() || v.trim().len() > 100 || v.chars().any(char::is_control))
    {
        return Err(serde::de::Error::custom("invalid watch bot allowlist"));
    }
    Ok(values.into_iter().map(|v| v.trim().to_owned()).collect())
}
impl Default for PullRequestWatchPolicy {
    fn default() -> Self {
        Self {
            checks_failed: PullRequestWatchWakeMode::React,
            checks_passed: PullRequestWatchWakeMode::React,
            human_remarks: PullRequestWatchWakeMode::React,
            bot_remarks: PullRequestWatchWakeMode::Ignore,
            allowed_bot_logins: Vec::new(),
            conflicts: PullRequestWatchWakeMode::React,
            conflict_max_idle_days: Some(3),
        }
    }
}

/// Connections on this network as `host_status` shows them (docs/design/pen-lan-off.md). Present only on a host
/// that drives Pen's switch; the UI shows the switch only then.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LanConnectionsStatus {
    /// Pen listens on this network now (the setting, or an open Add a machine dialog).
    pub enabled: bool,
    /// The person's setting (`HostSettings.lanConnections`); absent until the first start after the update decides it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub setting: Option<bool>,
    /// The person's direct connections mode ([HostSettings::direct_mode_setting]): off, tailnet or lan; absent while
    /// undecided, off on Windows. `setting` is true exactly when this is lan.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub mode: Option<DirectMode>,
    /// True while an Add a machine dialog holds connections open (rule 4 B), whatever the setting says.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub leased: bool,
    /// Why it matters that the setting is on: `relayless` while this machine has no usable relay and other machines
    /// or phones reach it directly, so turning it off would disconnect them. Absent otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub reason: Option<String>,
    /// True on Windows: relay only, the switch cannot turn on (rule 3).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub relay_only: bool,
    /// Pen's listener state: "off", "failed" or its address; absent before Pen answers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub direct: Option<String>,
    /// Why the listener failed, when `direct` is "failed".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub direct_error: Option<String>,
}

/// How other machines and phones may reach this one directly (Pen's op direct.set mode, contract "Direct listener"
/// v1.16): `off` is relay only; `tailnet` listens on this machine's Tailscale addresses only (no wildcard listener, no
/// LAN discovery, so no Local Network prompt); `lan` listens on every interface with LAN discovery, Tailscale included.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum DirectMode {
    Off,
    Tailnet,
    Lan,
}

impl DirectMode {
    /// The wire text: "off", "tailnet" or "lan".
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Tailnet => "tailnet",
            Self::Lan => "lan",
        }
    }

    /// The wire text read back; None for anything else (a newer mode reads as unknown).
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "off" => Some(Self::Off),
            "tailnet" => Some(Self::Tailnet),
            "lan" => Some(Self::Lan),
            _ => None,
        }
    }

    /// The v1.12 switch's mode: on is lan, off (or a payload without it) is off.
    pub fn from_lan(on: bool) -> Self {
        if on { Self::Lan } else { Self::Off }
    }
}

/// The apps a person adds to, or takes out of, the list of apps agents may not see or use on phones.
/// Bundle or package identifiers in lowercase. Only a person changes it (`SETTINGS_ACCESS`
/// `protectedPhoneApps`); it is no part of any settings patch.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PhoneProtectedApps {
    /// Always protected, also while `blockSensitiveApps` is off.
    #[serde(default)]
    pub added: BTreeSet<String>,
    /// Built-in sensitive apps the person allows while `blockSensitiveApps` is on. Password
    /// managers, authenticators, wallets and sign-in prompts of the system can not be allowed. A
    /// device driven by the native iPhone helper keeps the helper's own whole list.
    #[serde(default)]
    pub excluded: BTreeSet<String>,
}

impl PhoneProtectedApps {
    pub fn is_empty(&self) -> bool {
        self.added.is_empty() && self.excluded.is_empty()
    }
}

/// Policy settings for mobile and physical device automation (`Settings -> Devices`). Every guard
/// here is opt-in and defaults to `false`, so agent device control works hands-free by default.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DeviceSettings {
    /// Opt-in guard that blocks sensitive banking, wallet, and password apps during device
    /// automation (default `false`).
    #[serde(default)]
    pub block_sensitive_apps: bool,
    /// Opt-in privacy curtain on Android `FLAG_SECURE` screens during Phone Use (default `false`).
    #[serde(default)]
    pub phone_secure_screen_curtain: bool,
    /// The person's own changes to the list of protected apps. Absent while there are none.
    #[serde(default, skip_serializing_if = "PhoneProtectedApps::is_empty")]
    #[ts(as = "Option<PhoneProtectedApps>", optional)]
    pub protected_apps: PhoneProtectedApps,
}
