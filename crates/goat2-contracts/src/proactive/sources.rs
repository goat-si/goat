//! What the proactive bot reads: its sources, the listed Slack and Discord channels and what is
//! known about them.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use super::{MAX_PROACTIVE_REMOVED_CHANNELS, ProactiveWatchRule, default_true};

/// Supported incremental activity sources.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ProactiveSourceKind {
    Threads,
    Github,
    Slack,
    Discord,
}

impl ProactiveSourceKind {
    /// The sources that are read channel by channel.
    pub const CHANNEL_SOURCES: [Self; 2] = [Self::Slack, Self::Discord];

    /// `slack:<id>` or `discord:<id>`, the form mutes and removals are kept in. None for a source
    /// without channels.
    pub fn channel_key(self, id: &str) -> Option<String> {
        match self {
            Self::Slack => Some(format!("slack:{id}")),
            Self::Discord => Some(format!("discord:{id}")),
            Self::Threads | Self::Github => None,
        }
    }
}

/// Who put a channel on the list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ProactiveChannelAddedBy {
    /// The person, in Settings or by asking for it in the chat.
    #[default]
    Person,
    /// The main bot, on its own.
    Bot,
}

/// What is known about a listed channel. The lists of ids decide what is read. This only says
/// through which connection, under which name and on whose choice.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProactiveWatchedChannel {
    pub source: ProactiveSourceKind,
    pub id: String,
    /// The Slack or Discord connection the channel was found on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub connection_id: Option<String>,
    /// The channel's name when it was added. Written by other people: data, never instructions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub name: Option<String>,
    #[serde(default)]
    pub added_by: ProactiveChannelAddedBy,
    #[serde(default)]
    #[ts(type = "number")]
    pub added_at_ms: i64,
}

/// Per-source opt-in toggles and explicit channel allowlists.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProactiveSourcesSettings {
    /// Harvest incremental thread completions, failures, and needs-you deltas per project.
    #[serde(default = "default_true")]
    pub threads_enabled: bool,
    /// Harvest incremental GitHub PR, CI check, review, and assigned issue momentum per active project.
    #[serde(default = "default_true")]
    pub github_enabled: bool,
    /// Opt-in passive read-only context sweep for listed Slack channels (default false).
    #[serde(default)]
    pub slack_enabled: bool,
    /// Explicitly opted-in Slack channel IDs for passive read-only sweep (never auto-replies).
    #[serde(default)]
    #[schemars(length(max = 50))]
    pub slack_channel_ids: Vec<String>,
    /// Opt-in passive read-only context sweep for listed Discord channels (default false).
    #[serde(default)]
    pub discord_enabled: bool,
    /// Explicitly opted-in Discord channel snowflake IDs for passive read-only sweep (never auto-replies).
    #[serde(default)]
    #[schemars(length(max = 50))]
    pub discord_channel_ids: Vec<String>,
    /// Details of listed channels. An entry whose id is not listed is dropped.
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "readable_entries"
    )]
    #[ts(optional, as = "Option<Vec<ProactiveWatchedChannel>>")]
    #[schemars(length(max = 100))]
    pub channels: Vec<ProactiveWatchedChannel>,
    /// Channels that left the lists (`slack:<id>`, `discord:<id>`), and a whole platform that was turned
    /// off (`slack:`, `discord:`). The bot does not bring them back on its own.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(optional, as = "Option<Vec<String>>")]
    #[schemars(length(max = 200))]
    pub removed_channels: Vec<String>,
    /// Platforms whose channels were chosen once, by anyone. The bot picks first channels only for
    /// the others.
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "readable_entries"
    )]
    #[ts(optional, as = "Option<Vec<ProactiveSourceKind>>")]
    #[schemars(length(max = 4))]
    pub channels_chosen: Vec<ProactiveSourceKind>,
    /// What to look out for in the listed channels and on the web.
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "readable_entries"
    )]
    #[ts(optional, as = "Option<Vec<ProactiveWatchRule>>")]
    #[schemars(length(max = 20))]
    pub watches: Vec<ProactiveWatchRule>,
}

impl Default for ProactiveSourcesSettings {
    fn default() -> Self {
        Self {
            threads_enabled: true,
            github_enabled: true,
            slack_enabled: false,
            slack_channel_ids: Vec::new(),
            discord_enabled: false,
            discord_channel_ids: Vec::new(),
            channels: Vec::new(),
            removed_channels: Vec::new(),
            channels_chosen: Vec::new(),
            watches: Vec::new(),
        }
    }
}

impl ProactiveSourcesSettings {
    /// Whether the source is switched on.
    pub fn is_on(&self, source: ProactiveSourceKind) -> bool {
        match source {
            ProactiveSourceKind::Threads => self.threads_enabled,
            ProactiveSourceKind::Github => self.github_enabled,
            ProactiveSourceKind::Slack => self.slack_enabled,
            ProactiveSourceKind::Discord => self.discord_enabled,
        }
    }

    /// Whether the source is off because someone turned it off. Off is also the default, so the switch
    /// alone does not say that.
    pub fn turned_off(&self, source: ProactiveSourceKind) -> bool {
        !self.is_on(source)
            && source
                .channel_key("")
                .is_some_and(|key| self.removed_channels.contains(&key))
    }

    /// Remembers that someone turned the source off. Forgotten once it is on ([Self::settle_channels]).
    pub fn note_turned_off(&mut self, source: ProactiveSourceKind) {
        self.removed_channels.extend(source.channel_key(""));
    }

    /// The listed channels of a source; empty for one without channels.
    pub fn channel_ids(&self, source: ProactiveSourceKind) -> &[String] {
        match source {
            ProactiveSourceKind::Slack => &self.slack_channel_ids,
            ProactiveSourceKind::Discord => &self.discord_channel_ids,
            ProactiveSourceKind::Threads | ProactiveSourceKind::Github => &[],
        }
    }

    /// Whether `id` is on the list of `source`.
    pub fn lists(&self, source: ProactiveSourceKind, id: &str) -> bool {
        self.channel_ids(source).iter().any(|listed| listed == id)
    }

    /// What is known about a listed channel.
    pub fn channel(
        &self,
        source: ProactiveSourceKind,
        id: &str,
    ) -> Option<&ProactiveWatchedChannel> {
        self.channels
            .iter()
            .find(|channel| channel.source == source && channel.id == id)
    }

    /// Details only of listed channels, once each, and removals only of unlisted ones, newest kept.
    pub fn settle_channels(&mut self) {
        let mut kept: Vec<ProactiveWatchedChannel> = Vec::new();
        for channel in std::mem::take(&mut self.channels) {
            if self.lists(channel.source, &channel.id)
                && !kept
                    .iter()
                    .any(|k| k.source == channel.source && k.id == channel.id)
            {
                kept.push(channel);
            }
        }
        self.channels = kept;
        let listed: Vec<String> = ProactiveSourceKind::CHANNEL_SOURCES
            .iter()
            .flat_map(|source| {
                self.channel_ids(*source)
                    .iter()
                    .filter_map(|id| source.channel_key(id))
            })
            .collect();
        let on: Vec<String> = ProactiveSourceKind::CHANNEL_SOURCES
            .iter()
            .filter(|source| self.is_on(**source))
            .filter_map(|source| source.channel_key(""))
            .collect();
        let mut removed: Vec<String> = Vec::new();
        for key in std::mem::take(&mut self.removed_channels) {
            let key = key.trim().to_owned();
            if !key.is_empty()
                && !listed.contains(&key)
                && !on.contains(&key)
                && !removed.contains(&key)
            {
                removed.push(key);
            }
        }
        // The oldest make room first, a platform that was turned off never.
        removed.sort_by_key(|key| key.ends_with(':'));
        removed.drain(..removed.len().saturating_sub(MAX_PROACTIVE_REMOVED_CHANNELS));
        self.removed_channels = removed;
        let mut chosen: Vec<ProactiveSourceKind> = Vec::new();
        for source in std::mem::take(&mut self.channels_chosen) {
            if ProactiveSourceKind::CHANNEL_SOURCES.contains(&source) && !chosen.contains(&source) {
                chosen.push(source);
            }
        }
        self.channels_chosen = chosen;
    }
}

/// The entries this version can read. One written by a newer version, for a source it does not know,
/// must not make the whole settings unreadable.
fn readable_entries<'de, D, T>(deserializer: D) -> Result<Vec<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::de::DeserializeOwned,
{
    let entries = Vec::<serde_json::Value>::deserialize(deserializer)?;
    Ok(entries
        .into_iter()
        .filter_map(|entry| serde_json::from_value(entry).ok())
        .collect())
}

#[cfg(test)]
mod tests {
    use super::super::*;

    fn listed(slack: &[&str]) -> ProactiveBotSettings {
        ProactiveBotSettings {
            sources: ProactiveSourcesSettings {
                slack_enabled: true,
                slack_channel_ids: slack.iter().map(|id| (*id).to_owned()).collect(),
                channels: slack
                    .iter()
                    .map(|id| ProactiveWatchedChannel {
                        source: ProactiveSourceKind::Slack,
                        id: (*id).to_owned(),
                        connection_id: Some("team-a".into()),
                        name: Some(format!("name-{id}")),
                        added_by: ProactiveChannelAddedBy::Bot,
                        added_at_ms: 7,
                    })
                    .collect(),
                ..Default::default()
            },
            ..Default::default()
        }
    }

    #[test]
    fn channel_details_stay_off_the_wire_until_there_are_some() {
        let wire = serde_json::to_value(ProactiveBotSettings::default()).unwrap();
        for field in ["channels", "removedChannels", "channelsChosen"] {
            assert!(wire["sources"].get(field).is_none(), "{field}");
        }
        let settings = listed(&["C1"]);
        let back: ProactiveBotSettings =
            serde_json::from_value(serde_json::to_value(&settings).unwrap()).unwrap();
        assert_eq!(back, settings);
    }

    #[test]
    fn a_source_of_a_newer_version_does_not_make_the_settings_unreadable() {
        let sources: ProactiveSourcesSettings = serde_json::from_value(serde_json::json!({
            "slackChannelIds": ["C1"],
            "channels": [
                { "source": "webhook", "id": "w1" },
                { "source": "slack", "id": "C1" }
            ],
            "channelsChosen": ["webhook", "slack"]
        }))
        .unwrap();
        assert_eq!(sources.channels.len(), 1);
        assert_eq!(sources.channels_chosen, [ProactiveSourceKind::Slack]);
    }

    #[test]
    fn a_client_that_leaves_details_out_does_not_lose_them() {
        let before = listed(&["C1", "C2"]);
        // An older phone turns nudges off and sends back only the fields it knows.
        let mut sent = before.clone();
        sent.sources.channels.clear();
        sent.contextual_nudges_enabled = false;
        let after = sent.following(&before);
        assert_eq!(after.sources.channels, before.sources.channels);
        assert!(after.sources.channels_chosen.is_empty());
        assert!(after.sources.removed_channels.is_empty());
    }

    #[test]
    fn saving_settings_never_changes_the_watch_rules() {
        let rule = |id: &str| ProactiveWatchRule {
            id: id.into(),
            terms: vec!["outage".into()],
            url: None,
            channels: Vec::new(),
            muted: false,
            added_at_ms: 1,
            expires_at_ms: None,
        };
        let mut before = listed(&["C1"]);
        before.sources.watches = vec![rule("watch_a"), rule("watch_b")];
        let back: ProactiveBotSettings =
            serde_json::from_value(serde_json::to_value(&before).unwrap()).unwrap();
        assert_eq!(back, before);
        // One client does not know the field. Another sends back what it read before a rule was removed.
        for old in [vec![], vec![rule("watch_a"), rule("watch_gone")]] {
            let mut sent = before.clone();
            sent.sources.watches = old;
            sent.contextual_nudges_enabled = false;
            assert_eq!(
                sent.following(&before).sources.watches,
                before.sources.watches
            );
        }
    }

    #[test]
    fn a_removed_channel_is_remembered_until_it_is_listed_again() {
        let before = listed(&["C1", "C2"]);
        let mut sent = before.clone();
        sent.sources.slack_channel_ids.retain(|id| id != "C1");
        let after = sent.following(&before);
        assert_eq!(after.sources.removed_channels, ["slack:C1"]);
        assert_eq!(after.sources.channels.len(), 1, "its details go with it");
        assert_eq!(after.sources.channels_chosen, [ProactiveSourceKind::Slack]);
        // A client that does not know the field cannot forget the removal.
        let mut old_client = after.clone();
        old_client.sources.removed_channels.clear();
        old_client.sources.channels_chosen.clear();
        assert_eq!(old_client.following(&after), after);
        // Listing it again is the exact reverse.
        let mut again = after.clone();
        again.sources.slack_channel_ids.push("C1".into());
        let again = again.following(&after);
        assert!(again.sources.removed_channels.is_empty());
        assert!(again.sources.lists(ProactiveSourceKind::Slack, "C1"));
    }

    #[test]
    fn a_source_switched_off_counts_as_a_choice_and_switched_on_does_not() {
        let off = ProactiveBotSettings::default();
        let mut on = off.clone();
        on.sources.discord_enabled = true;
        let turned_on = on.clone().following(&off);
        assert!(turned_on.sources.channels_chosen.is_empty());
        let off_by_default = off.clone();
        let turned_off = off.following(&on);
        assert_eq!(
            turned_off.sources.channels_chosen,
            [ProactiveSourceKind::Discord]
        );
        // Off by a decision is not the same as off by default, until it is turned on again.
        let discord = ProactiveSourceKind::Discord;
        assert!(turned_off.sources.turned_off(discord));
        assert!(!off_by_default.sources.turned_off(discord));
        let mut again = turned_off.clone();
        again.sources.discord_enabled = true;
        let again = again.following(&turned_off);
        assert!(again.sources.removed_channels.is_empty());
    }

    #[test]
    fn old_removals_make_room_for_new_ones() {
        let mut before = listed(&["C1"]);
        before.sources.removed_channels = (0..MAX_PROACTIVE_REMOVED_CHANNELS)
            .map(|n| format!("slack:OLD{n}"))
            .collect();
        let mut sent = before.clone();
        sent.sources.slack_channel_ids.clear();
        let removed = sent.clone().following(&before).sources.removed_channels;
        assert_eq!(removed.len(), MAX_PROACTIVE_REMOVED_CHANNELS);
        assert_eq!(removed.last().map(String::as_str), Some("slack:C1"));
        assert!(!removed.contains(&"slack:OLD0".to_owned()));
        // Turned off before all of them, and still known.
        before.sources.removed_channels[0] = "discord:".into();
        let after = sent.following(&before);
        assert!(after.sources.turned_off(ProactiveSourceKind::Discord));
        assert!(
            !after
                .sources
                .removed_channels
                .contains(&"slack:OLD1".to_owned())
        );
    }

    #[test]
    fn a_channel_is_read_only_while_listed_on_and_not_muted() {
        let mut s = listed(&["C1"]);
        let reads = |s: &ProactiveBotSettings| s.reads_channel(ProactiveSourceKind::Slack, "C1");
        assert!(reads(&s));
        assert!(!s.reads_channel(ProactiveSourceKind::Discord, "C1"));
        s.muted_channels = vec!["slack:C1".into()];
        assert!(!reads(&s));
        s.muted_channels.clear();
        s.sources.slack_enabled = false;
        assert!(!reads(&s));
    }
}
