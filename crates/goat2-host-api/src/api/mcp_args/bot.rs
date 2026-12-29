use goat2_contracts::ThreadId;
use serde::{Deserialize, Serialize};

/// \`bot.notes_read\` / \`goat_bot_notes_read\`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BotNotesReadArgs {
    /// Words to match older notes against (the newest notes always show).
    #[serde(default)]
    pub query: Option<String>,
}

/// A condition watched by `bot.wait_until`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum WaitCondition {
    UrlContains { url: String, text: String },
    UrlMissing { url: String, text: String },
    FileExists { path: String },
    FileMissing { path: String },
    FileChanged { path: String },
    ProcessGone { pid: u32 },
    ThreadIdle { thread_id: ThreadId },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BotWaitUntilArgs {
    pub condition: WaitCondition,
    #[serde(default)]
    pub ttl_seconds: Option<u64>,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub client_request_id: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BotListWaitsArgs {}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BotCancelWaitArgs {
    pub wait_id: String,
    #[serde(default)]
    pub client_request_id: Option<String>,
}

#[cfg(test)]
mod wait_args_tests {
    use super::*;

    #[test]
    fn wait_arguments_use_tagged_conditions_and_reject_unknown_fields() {
        let args: BotWaitUntilArgs = serde_json::from_str(
            r#"{"condition":{"kind":"thread_idle","threadId":"thread-1"},"ttlSeconds":60}"#,
        )
        .unwrap();
        assert_eq!(args.ttl_seconds, Some(60));
        assert!(matches!(args.condition, WaitCondition::ThreadIdle { .. }));
        assert!(serde_json::from_str::<BotListWaitsArgs>(r#"{"extra":true}"#).is_err());
        assert!(
            serde_json::from_str::<BotCancelWaitArgs>(r#"{"waitId":"x","extra":true}"#).is_err()
        );
    }
}

/// `bot.propose` / `goat_bot_propose`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BotProposeArgs {
    pub name: String,
    #[serde(default)]
    pub face: Option<goat2_contracts::BotFace>,
    pub purpose: String,
    #[serde(default)]
    pub instructions: Option<String>,
    pub reason: String,
    pub client_request_id: String,
}

/// `bot.proposals`: reconcile the calling bot's proposal request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BotProposalsArgs {
    pub client_request_id: String,
}

/// \`bot.notes_change\` / \`goat_bot_notes_change\`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BotNotesChangeArgs {
    /// The note, one line, at most 500 characters (longer is cut).
    pub note: String,
    /// The text of the earlier note this one replaces.
    #[serde(default)]
    pub replaces: Option<String>,
    #[serde(default)]
    pub client_request_id: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProactiveMuteKind {
    Repo,
    Project,
    Slack,
    Discord,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProactiveMuteTarget {
    pub source: ProactiveMuteKind,
    pub id: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProactiveChannelSource {
    Slack,
    Discord,
}

/// A channel to watch, or to stop watching.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProactiveChannelTarget {
    pub source: ProactiveChannelSource,
    pub id: String,
    /// Left out, the host finds the connection that sees the channel.
    #[serde(default)]
    pub connection_id: Option<String>,
}

/// Something to look out for: words in the watched channels, or news at a web address.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProactiveWatchAdd {
    #[serde(default)]
    pub words: Option<Vec<String>>,
    /// The https address of a page or feed, as the person wrote it.
    #[serde(default)]
    pub url: Option<String>,
    /// Only these watched channels (`slack:<id>`, `discord:<id>`).
    #[serde(default)]
    pub channels: Option<Vec<String>>,
    #[serde(default)]
    pub expires_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProactiveWatchChange {
    pub id: String,
    #[serde(default)]
    pub muted: Option<bool>,
    /// `null` removes the end.
    #[serde(default, deserialize_with = "present_or_null")]
    pub expires_at: Option<Option<String>>,
}

fn present_or_null<'de, D>(deserializer: D) -> Result<Option<Option<String>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Option::<String>::deserialize(deserializer).map(Some)
}

/// `bot.proactive_update` / `goat_bot_proactive_update`. A field left out stays as it is. Watching a
/// channel only reads it: no field lets the bot post.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BotProactiveUpdateArgs {
    #[serde(default)]
    pub enabled: Option<bool>,
    #[serde(default)]
    pub level: Option<goat2_contracts::ProactiveLevel>,
    /// True pauses until resumed, false resumes.
    #[serde(default)]
    pub paused: Option<bool>,
    #[serde(default)]
    pub pause_hours: Option<u32>,
    /// A local time (`2026-12-23T09:00`) or one with an offset.
    #[serde(default)]
    pub pause_until: Option<String>,
    #[serde(default)]
    pub morning_briefing: Option<bool>,
    /// `HH:MM`, 24-hour.
    #[serde(default)]
    pub morning_time: Option<String>,
    /// 0 is Sunday, 6 is Saturday.
    #[serde(default)]
    pub morning_weekdays: Option<Vec<u8>>,
    #[serde(default)]
    pub nudges: Option<bool>,
    #[serde(default)]
    pub threads: Option<bool>,
    #[serde(default)]
    pub github: Option<bool>,
    #[serde(default)]
    pub mute: Option<ProactiveMuteTarget>,
    #[serde(default)]
    pub unmute: Option<ProactiveMuteTarget>,
    #[serde(default)]
    pub add_channels: Option<Vec<ProactiveChannelTarget>>,
    #[serde(default)]
    pub remove_channels: Option<Vec<ProactiveChannelTarget>>,
    /// Whether the listed Slack channels are read.
    #[serde(default)]
    pub slack: Option<bool>,
    /// Whether the listed Discord channels are read.
    #[serde(default)]
    pub discord: Option<bool>,
    /// The bot chose this itself; the person did not ask for these channels.
    #[serde(default)]
    pub own_choice: Option<bool>,
    #[serde(default)]
    pub add_watches: Option<Vec<ProactiveWatchAdd>>,
    #[serde(default)]
    pub update_watches: Option<Vec<ProactiveWatchChange>>,
    /// Ids of the rules to remove.
    #[serde(default)]
    pub remove_watches: Option<Vec<String>>,
}
