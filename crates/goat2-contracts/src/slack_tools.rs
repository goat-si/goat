//! Slack agent tools (`catalog/slack.json` in goat2-host-mcp-catalog):
//!
//! - Slack not connected on this host: no Slack tool is listed, described or callable.
//! - Connected: every tool but search is listed. The current conversation tools (reply, thread
//!   read, react, upload) act on the Slack conversation the caller answers. The workspace tools
//!   (list conversations, send, read any thread or channel, members, user lookup) run for an
//!   owner caller: a GOAT thread whose lineage crosses no external boundary.
//! - For an external caller (a Slack conversation with a sender not linked to the owner, any
//!   Discord or Telegram conversation, their children), member lookup and channel history keep
//!   their opt-ins ([SlackToolGate::external_refusal]; history only for allowlisted channels) and
//!   the other workspace tools are refused.
//! - Search needs its opt-in and a saved user token for every caller.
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
    pub const PATHS: [(&'static str, SlackToolTier); 11] = [
        ("slack.reply", Self::Connected),
        ("slack.thread_read", Self::Connected),
        ("slack.react", Self::Connected),
        ("slack.upload", Self::Connected),
        ("slack.channels_list", Self::Connected),
        ("slack.send", Self::Connected),
        ("slack.join", Self::Connected),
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

/// What this host's Slack connections turn on for agents, as plain switches cheap enough to read
/// on every tool listing. The default (all off) lists no Slack tool. `members` and `history` are
/// the opt-ins for external callers only; an owner caller never needs them.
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

    /// The gate of several connections: a tool is on when any running connection turns it on.
    pub fn union(self, other: Self) -> Self {
        Self {
            connected: self.connected || other.connected,
            members: self.members || other.members,
            history: self.history || other.history,
            search: self.search || other.search,
        }
    }

    /// Why `tier` is unavailable to every caller: Slack not connected, or search without its
    /// opt-in and user token. Member lookup and history are listed whenever Slack is connected;
    /// an external caller's opt-ins are checked at call time ([Self::external_refusal]).
    pub fn refusal(self, tier: SlackToolTier) -> Option<SlackToolRefusal> {
        if !self.connected {
            return Some(SlackToolRefusal {
                code: "slack_not_connected",
                message: "Slack is not connected on this host.",
            });
        }
        match tier {
            SlackToolTier::Search => self.tier_refusal(tier),
            _ => None,
        }
    }

    /// Why `tier` is unavailable to an external caller (a Slack user not linked to the owner, a
    /// Discord or Telegram conversation, or their children): the opt-ins of the old tiers.
    pub fn external_refusal(self, tier: SlackToolTier) -> Option<SlackToolRefusal> {
        self.refusal(tier).or_else(|| self.tier_refusal(tier))
    }

    fn tier_refusal(self, tier: SlackToolTier) -> Option<SlackToolRefusal> {
        let (on, code, message) = match tier {
            SlackToolTier::Connected => return None,
            SlackToolTier::Members => (
                self.members,
                "slack_members_opt_in_required",
                "Member lookup for people writing in Slack is off. Turn it on in Settings > Channels > Slack (needs users:read).",
            ),
            SlackToolTier::History => (
                self.history,
                "slack_history_opt_in_required",
                "Channel history for people writing in Slack is off or has no allowed channels. Turn it on in Settings > Channels > Slack.",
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

/// Bot scopes GOAT needs to answer in Slack at all: a missing one breaks the connection.
pub const SLACK_REQUIRED_BOT_SCOPES: [&str; 3] = ["chat:write", "im:history", "app_mentions:read"];

/// Bot scopes the agent tools use: a missing one turns one tool or case off.
pub const SLACK_FEATURE_BOT_SCOPES: [&str; 19] = [
    "assistant:write",
    "channels:history",
    "groups:history",
    "channels:read",
    "groups:read",
    "im:read",
    "im:write",
    "mpim:read",
    "mpim:history",
    "users:read",
    "users:read.email",
    "team:read",
    "chat:write.public",
    "chat:write.customize",
    "channels:join",
    "reactions:write",
    "files:read",
    "files:write",
    "mpim:write",
];

/// The scopes a Slack app's bot token holds against what GOAT uses, read from the
/// `x-oauth-scopes` header Slack sends with Web API answers.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SlackScopeReport {
    /// The token's scopes; absent while no Slack answer carried the header (unknown, which is
    /// not the same as nothing missing).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub granted: Option<Vec<String>>,
    /// Missing scopes the connection needs ([SLACK_REQUIRED_BOT_SCOPES]).
    #[serde(default)]
    pub missing_required: Vec<String>,
    /// Missing scopes some agent tools use ([SLACK_FEATURE_BOT_SCOPES]).
    #[serde(default)]
    pub missing_feature: Vec<String>,
}

impl SlackScopeReport {
    /// The report for an observed header value (comma separated, as Slack sends it); None when
    /// no answer carried the header yet.
    pub fn from_header(header: Option<&str>) -> Self {
        let Some(header) = header else {
            return Self::default();
        };
        let mut granted: Vec<String> = header
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect();
        granted.sort();
        granted.dedup();
        let missing = |wanted: &[&str]| -> Vec<String> {
            wanted
                .iter()
                .filter(|w| !granted.iter().any(|g| g == *w))
                .map(|w| (*w).to_owned())
                .collect()
        };
        Self {
            missing_required: missing(&SLACK_REQUIRED_BOT_SCOPES),
            missing_feature: missing(&SLACK_FEATURE_BOT_SCOPES),
            granted: Some(granted),
        }
    }

    /// Whether the token is known to hold `scope`; None while unknown.
    pub fn holds(&self, scope: &str) -> Option<bool> {
        self.granted
            .as_ref()
            .map(|granted| granted.iter().any(|g| g == scope))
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
        for (path, tier) in SlackToolTier::PATHS {
            assert!(gate.hides(path), "{path}");
            assert_eq!(
                gate.external_refusal(tier).map(|r| r.code),
                Some("slack_not_connected")
            );
        }
        assert_eq!(
            SlackToolGate::default(),
            SlackToolGate::new(false, &SlackToolOptIns::default(), false)
        );
    }

    #[test]
    fn connected_without_opt_ins_lists_every_tool_but_search() {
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
                "slack.upload",
                "slack.channels_list",
                "slack.send",
                "slack.join",
                "slack.members_list",
                "slack.user_lookup",
                "slack.history",
            ]
        );
    }

    #[test]
    fn external_callers_keep_each_opt_in_and_its_precondition() {
        let off = SlackToolGate::new(true, &SlackToolOptIns::default(), true);
        assert_eq!(
            off.external_refusal(SlackToolTier::Members).map(|r| r.code),
            Some("slack_members_opt_in_required")
        );
        assert_eq!(off.external_refusal(SlackToolTier::Connected), None);

        let members = SlackToolGate::new(true, &opt_ins(true, false, &[], false), false);
        assert_eq!(members.external_refusal(SlackToolTier::Members), None);
        assert!(members.external_refusal(SlackToolTier::History).is_some());

        let history_no_channels =
            SlackToolGate::new(true, &opt_ins(false, true, &[], false), false);
        assert_eq!(
            history_no_channels
                .external_refusal(SlackToolTier::History)
                .map(|r| r.code),
            Some("slack_history_opt_in_required")
        );
        let history =
            SlackToolGate::new(true, &opt_ins(false, true, &["C0123456789"], false), false);
        assert_eq!(history.external_refusal(SlackToolTier::History), None);

        let search_no_token = SlackToolGate::new(true, &opt_ins(false, false, &[], true), false);
        assert_eq!(
            search_no_token
                .refusal(SlackToolTier::Search)
                .map(|r| r.code),
            Some("slack_search_opt_in_required")
        );
        assert!(search_no_token.hides("slack.search"));
        let search = SlackToolGate::new(true, &opt_ins(false, false, &[], true), true);
        assert!(!search.hides("slack.search"));
    }

    #[test]
    fn union_turns_a_tool_on_when_any_connection_does() {
        let a = SlackToolGate::new(true, &SlackToolOptIns::default(), false);
        let b = SlackToolGate::new(false, &opt_ins(true, false, &[], true), true);
        let both = a.union(b);
        assert!(both.connected && !both.members && !both.search);
        let c = SlackToolGate::new(true, &opt_ins(false, false, &[], true), true);
        assert!(a.union(c).search);
    }

    #[test]
    fn scope_report_tells_unknown_from_complete() {
        let unknown = SlackScopeReport::from_header(None);
        assert_eq!(unknown.granted, None);
        assert!(unknown.missing_required.is_empty() && unknown.missing_feature.is_empty());
        assert_eq!(unknown.holds("chat:write"), None);

        let old = SlackScopeReport::from_header(Some(
            " chat:write,im:history , app_mentions:read,channels:history",
        ));
        assert!(old.missing_required.is_empty());
        assert!(old.missing_feature.contains(&"users:read".to_owned()));
        assert!(old.missing_feature.contains(&"channels:join".to_owned()));
        assert!(!old.missing_feature.contains(&"channels:history".to_owned()));
        assert_eq!(old.holds("chat:write"), Some(true));
        assert_eq!(old.holds("im:write"), Some(false));

        let broken = SlackScopeReport::from_header(Some(""));
        assert_eq!(broken.granted, Some(vec![]));
        assert_eq!(broken.missing_required, SLACK_REQUIRED_BOT_SCOPES);
        let wire = serde_json::to_value(&old).unwrap();
        assert!(wire["granted"].is_array() && wire["missingFeature"].is_array());
        assert!(
            serde_json::to_value(&unknown)
                .unwrap()
                .get("granted")
                .is_none()
        );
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
