//! Host settings a person changes from the UI (structure/71 I-2), kept in
//! `<dataDir>/settings.json` as [HostSettingsFile].

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::attention::GoatBotAlerts;

/// [HostSettingsFile::version] this build writes. A reader refuses any other value
/// (no-downgrade rule).
pub const HOST_SETTINGS_FILE_VERSION: u32 = 1;

/// Settings the host applies. Each field has a default, so a file written by an older build reads.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct HostSettings {
    /// Which bot attention events reach the person (v1 `goatBotAlerts`,
    /// goatBotSessionRouting.ts:8-10); default `needs_you` (owner O-5).
    #[serde(default = "default_goat_bot_alerts")]
    pub goat_bot_alerts: GoatBotAlerts,
    /// Default for new worktrees whose strategy leaves `startFromOrigin` out (v1
    /// `newWorktreesStartFromOrigin`, packages/contracts/src/settings.ts:1307-1309 @916b5ccc1b2):
    /// true creates them from the remote-tracking base ref. Default true, so a settings.json
    /// written before this field reads as true. An older build that rewrites the file drops it,
    /// and it then reads back as true. A per-project override is not in this contract yet.
    #[serde(default = "default_true")]
    pub new_worktrees_start_from_origin: bool,
}

fn default_goat_bot_alerts() -> GoatBotAlerts {
    GoatBotAlerts::NeedsYou
}

fn default_true() -> bool {
    true
}

impl Default for HostSettings {
    fn default() -> Self {
        Self {
            goat_bot_alerts: default_goat_bot_alerts(),
            new_worktrees_start_from_origin: true,
        }
    }
}

/// `<dataDir>/settings.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct HostSettingsFile {
    /// Always [HOST_SETTINGS_FILE_VERSION]; any other value is refused, so a build never rewrites
    /// a newer file it cannot fully read.
    #[serde(with = "host_settings_file_version")]
    #[ts(type = "1")]
    #[schemars(with = "u32", extend("const" = 1))]
    pub version: u32,
    pub settings: HostSettings,
}

mod host_settings_file_version {
    use serde::{Deserialize, Deserializer, Serializer, de, ser};
    pub fn serialize<S: Serializer>(v: &u32, s: S) -> Result<S::Ok, S::Error> {
        if *v != super::HOST_SETTINGS_FILE_VERSION {
            return Err(ser::Error::custom("unsupported settings.json version"));
        }
        s.serialize_u32(*v)
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<u32, D::Error> {
        let v = u32::deserialize(d)?;
        if v != super::HOST_SETTINGS_FILE_VERSION {
            return Err(de::Error::custom(format!(
                "unsupported settings.json version {v}"
            )));
        }
        Ok(v)
    }
}
