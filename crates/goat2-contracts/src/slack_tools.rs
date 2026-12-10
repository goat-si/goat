//! Slack agent tools in three tiers (`catalog/slack.json` in goat2-host-mcp-catalog):
//!
//! - Tier 0, Slack not connected on this host: no Slack tool is listed, described or callable.
//! - Tier 1, connected: reply in the current Slack thread, read that thread, react, upload a file.
//! - Tier 2, each behind its own opt-in and Slack scope: member lookup (`users:read`), channel
//!   history (`channels:history` / `groups:history`, only allowlisted channels) and search
//!   (`search:read`, only with a user token, only in the owner's own DM with the bot).
//!
//! Every gate here fails closed: a missing connection, opt-in, allowlist or token refuses the call.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// Most channels the history opt-in may name.
pub const SLACK_HISTORY_CHANNEL_LIMIT: usize = 100;

/// The Slack tools a person turned on beyond the connected defaults (Settings > Channels > Slack).
/// All are off until turned on; each needs its own scope in the Slack app.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SlackToolOptIns {
    /// `slack.members_list` / `slack.user_lookup` (`users:read`).
    #[serde(default)]
    pub members: bool,
    /// `slack.history` (`channels:history`, `groups:history`) for the channels below only.
    #[serde(default)]
    pub history: bool,
    #[serde(default)]
    pub history_channel_ids: Vec<String>,
    /// `slack.search` (user scope `search:read`): needs the user token saved with the connection.
    #[serde(default)]
    pub search: bool,
}

/// Which tier a Slack tool path belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SlackToolTier {
    Connected,
    Members,
    History,
    Search,
}

impl SlackToolTier {
    /// Every Slack tool path with its tier, in catalog order.
    pub const PATHS: [(&'static str, SlackToolTier); 8] = [
        ("slack.reply", Self::Connected),
        ("slack.thread_read", Self::Connected),
        ("slack.react", Self::Connected),
        ("slack.upload", Self::Connected),
        ("slack.members_list", Self::Members),
        ("slack.user_lookup", Self::Members),
        ("slack.history", Self::History),
        ("slack.search", Self::Search),
    ];

    /// The tier of a Slack tool path; None for every other path.
    pub fn of_path(path: &str) -> Option<Self> {
        Self::PATHS
            .iter()
            .find(|(known, _)| *known == path)
            .map(|(_, tier)| *tier)
    }

    /// The catalog's `slackTier` spelling.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Connected => "connected",
            Self::Members => "members",
            Self::History => "history",
            Self::Search => "search",
        }
    }
}

/// Why a Slack tool is not available now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SlackToolRefusal {
    pub code: &'static str,
    pub message: &'static str,
}

/// What this host's Slack connection turns on for agents, as plain switches cheap enough to read
/// on every tool listing. The default (all off) is Tier 0.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SlackToolGate {
    pub connected: bool,
    pub members: bool,
    pub history: bool,
    pub search: bool,
}

impl SlackToolGate {
    /// The gate of a connection: a tier needs the connection running, its opt-in, and for history
    /// at least one allowlisted channel, for search a saved user token.
    pub fn new(connected: bool, opt_ins: &SlackToolOptIns, has_user_token: bool) -> Self {
        Self {
            connected,
            members: connected && opt_ins.members,
            history: connected && opt_ins.history && !opt_ins.history_channel_ids.is_empty(),
            search: connected && opt_ins.search && has_user_token,
        }
    }

    pub fn refusal(self, tier: SlackToolTier) -> Option<SlackToolRefusal> {
        if !self.connected {
            return Some(SlackToolRefusal {
                code: "slack_not_connected",
                message: "Slack is not connected on this host.",
            });
        }
        let (on, code, message) = match tier {
            SlackToolTier::Connected => return None,
            SlackToolTier::Members => (
                self.members,
                "slack_members_opt_in_required",
                "Member lookup is off. Turn it on in Settings > Channels > Slack (needs users:read).",
            ),
            SlackToolTier::History => (
                self.history,
                "slack_history_opt_in_required",
                "Channel history is off or has no allowed channels. Turn it on in Settings > Channels > Slack.",
            ),
            SlackToolTier::Search => (
                self.search,
                "slack_search_opt_in_required",
                "Search is off or has no user token. Turn it on in Settings > Channels > Slack.",
            ),
        };
        (!on).then_some(SlackToolRefusal { code, message })
    }

    /// Whether `path` is a Slack tool this gate keeps from agents (unlisted, undescribed, refused).
    /// Paths outside the Slack tools are never held back here.
    pub fn hides(self, path: &str) -> bool {
        SlackToolTier::of_path(path).is_some_and(|tier| self.refusal(tier).is_some())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opt_ins(members: bool, history: bool, channels: &[&str], search: bool) -> SlackToolOptIns {
        SlackToolOptIns {
            members,
            history,
            history_channel_ids: channels.iter().map(|c| (*c).to_owned()).collect(),
            search,
        }
    }

    #[test]
    fn unconnected_hides_every_slack_tool_even_with_every_opt_in() {
        let gate = SlackToolGate::new(false, &opt_ins(true, true, &["C0123456789"], true), true);
        for (path, _) in SlackToolTier::PATHS {
            assert!(gate.hides(path), "{path}");
        }
        assert_eq!(
            SlackToolGate::default(),
            SlackToolGate::new(false, &SlackToolOptIns::default(), false)
        );
        assert_eq!(
            gate.refusal(SlackToolTier::Connected).map(|r| r.code),
            Some("slack_not_connected")
        );
    }

    #[test]
    fn connected_without_opt_ins_shows_tier_one_only() {
        let gate = SlackToolGate::new(true, &SlackToolOptIns::default(), true);
        let shown: Vec<&str> = SlackToolTier::PATHS
            .iter()
            .map(|(p, _)| *p)
            .filter(|p| !gate.hides(p))
            .collect();
        assert_eq!(
            shown,
            [
                "slack.reply",
                "slack.thread_read",
                "slack.react",
                "slack.upload"
            ]
        );
    }

    #[test]
    fn each_tier_two_tool_needs_its_own_opt_in_and_precondition() {
        let members = SlackToolGate::new(true, &opt_ins(true, false, &[], false), false);
        assert!(!members.hides("slack.members_list") && !members.hides("slack.user_lookup"));
        assert!(members.hides("slack.history") && members.hides("slack.search"));

        let history_no_channels =
            SlackToolGate::new(true, &opt_ins(false, true, &[], false), false);
        assert_eq!(
            history_no_channels
                .refusal(SlackToolTier::History)
                .map(|r| r.code),
            Some("slack_history_opt_in_required")
        );
        let history =
            SlackToolGate::new(true, &opt_ins(false, true, &["C0123456789"], false), false);
        assert!(!history.hides("slack.history") && history.hides("slack.members_list"));

        let search_no_token = SlackToolGate::new(true, &opt_ins(false, false, &[], true), false);
        assert_eq!(
            search_no_token
                .refusal(SlackToolTier::Search)
                .map(|r| r.code),
            Some("slack_search_opt_in_required")
        );
        let search = SlackToolGate::new(true, &opt_ins(false, false, &[], true), true);
        assert!(!search.hides("slack.search") && search.hides("slack.history"));
    }

    #[test]
    fn other_paths_are_never_hidden_and_opt_ins_default_off() {
        assert!(!SlackToolGate::default().hides("thread.read"));
        assert_eq!(SlackToolTier::of_path("slack.unknown"), None);
        let parsed: SlackToolOptIns = serde_json::from_str("{}").unwrap();
        assert_eq!(parsed, SlackToolOptIns::default());
        let wire = serde_json::to_value(opt_ins(true, true, &["C0123456789"], false)).unwrap();
        assert_eq!(
            wire,
            serde_json::json!({"members": true, "history": true, "historyChannelIds": ["C0123456789"], "search": false})
        );
    }
}
