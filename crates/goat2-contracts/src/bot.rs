//! Bots. Host-owned, stored as `<dataDir>/bots/<botId>.json`; the main bot GOAT exists from
//! first start. Each bot owns one `bot` thread.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::ids::{BotId, ThreadId};
use crate::model::ModelSelection;

/// A bot's face, drawn by `packages/bot-face`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BotFace {
    pub shape: String,
    pub color: String,
    /// The GOAT mark instead of a generated face.
    pub goat: bool,
}

/// `main` is the GOAT bot; every other bot is a `member`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum BotRole {
    Main,
    Member,
}

/// `bots/<botId>.json` and the `bot_changed` payload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BotProfile {
    pub bot_id: BotId,
    pub name: String,
    pub purpose: String,
    pub face: BotFace,
    pub role: BotRole,
    /// The bot's own `bot` thread (v1 `sessionThreadId`).
    pub session_thread_id: ThreadId,
    /// v1 `defaultModelSelection`.
    pub default_model_selection: ModelSelection,
    /// v1 `BotInstructions`: at most 16384 characters, checked by serde and schema alike. v1's
    /// 16384 UTF-8 byte cap is enforced by the host's bot store, not by this contract.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::serde_util::instructions"
    )]
    #[ts(optional, as = "Option<String>")]
    #[schemars(with = "Option<String>", length(max = 16384))]
    pub instructions: Option<String>,
    /// RFC 3339 timestamp when this bot was archived; absent when active.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub archived_at: Option<String>,
    /// When true, this bot is bidirectionally isolated from shared account memory
    /// (`USER.md`, global `MEMORY.md`, shared topic pages, and shared episodic extraction).
    #[serde(default, skip_serializing_if = "crate::serde_util::is_false")]
    #[ts(as = "Option<bool>", optional)]
    pub exclude_shared_memory: bool,
    /// Pre-approved backup models (PRD v3 B1), tried in order when the bot's own model cannot
    /// run, on a host with the bot model policy on ([crate::BOT_MODEL_POLICY_CAPABILITY]). Empty
    /// (the default) = the bot never switches model by itself. An entry on another provider
    /// carries the person's consent ([crate::validate_approved_fallbacks]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(optional, as = "Option<Vec<crate::ApprovedFallback>>")]
    pub approved_fallbacks: Vec<crate::model_policy::ApprovedFallback>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ChannelBotNote {
    pub index: u32,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<String>")]
    pub date: Option<String>,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub replaces: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub replaced_by: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ChannelListBotNotesResult {
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<String>")]
    pub revision: Option<String>,
    pub notes: Vec<ChannelBotNote>,
    pub truncated: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ids::ProviderInstanceId;

    #[test]
    fn bot_profile_exclude_shared_memory_defaults_false_omits_when_false_and_roundtrips_true() {
        let legacy_json = serde_json::json!({
            "botId": "bot-1",
            "name": "Ops",
            "purpose": "Deploys",
            "face": { "shape": "round", "color": "#224466", "goat": false },
            "role": "member",
            "sessionThreadId": "thr-1",
            "defaultModelSelection": { "instanceId": "codex", "model": "gpt-5" }
        });
        let decoded: BotProfile = serde_json::from_value(legacy_json.clone()).unwrap();
        assert!(!decoded.exclude_shared_memory);
        let reencoded = serde_json::to_value(&decoded).unwrap();
        assert_eq!(reencoded, legacy_json);
        assert!(reencoded.get("excludeSharedMemory").is_none());

        let isolated = BotProfile {
            bot_id: BotId::new("bot-iso"),
            name: "Isolated".into(),
            purpose: "Private".into(),
            face: BotFace {
                shape: "square".into(),
                color: "#112233".into(),
                goat: false,
            },
            role: BotRole::Member,
            session_thread_id: ThreadId::new("thr-iso"),
            default_model_selection: ModelSelection {
                instance_id: ProviderInstanceId::new("codex"),
                model: "gpt-5".into(),
                options: None,
            },
            instructions: None,
            archived_at: None,
            exclude_shared_memory: true,
            approved_fallbacks: Vec::new(),
        };
        let encoded = serde_json::to_value(&isolated).unwrap();
        assert_eq!(encoded["excludeSharedMemory"], serde_json::json!(true));
        let roundtripped: BotProfile = serde_json::from_value(encoded).unwrap();
        assert_eq!(roundtripped, isolated);
    }
}
