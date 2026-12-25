//! What the person asked the main bot to look out for: words in the channels it reads, or a web page or feed.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// Most rules, of both kinds.
pub const MAX_PROACTIVE_WATCHES: usize = 20;
/// Most rules that read a web address.
pub const MAX_PROACTIVE_WEB_WATCHES: usize = 10;
/// Most words of one rule.
pub const MAX_PROACTIVE_WATCH_TERMS: usize = 10;
/// Longest word or phrase of a rule, in characters.
pub const MAX_PROACTIVE_WATCH_TERM_CHARS: usize = 64;

/// One rule. With `url` it reads that page or feed, without it the watched Slack and Discord channels.
/// Rules change only through their own actions; saving settings never touches them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProactiveWatchRule {
    pub id: String,
    /// Any of these words is a match. Empty only for a web rule: then everything new counts.
    #[serde(default)]
    #[schemars(length(max = 10))]
    pub terms: Vec<String>,
    /// The https address of a page or feed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub url: Option<String>,
    /// Only these watched channels (`slack:<id>`, `discord:<id>`). Empty means all of them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(optional, as = "Option<Vec<String>>")]
    #[schemars(length(max = 100))]
    pub channels: Vec<String>,
    #[serde(default)]
    pub muted: bool,
    #[serde(default)]
    #[ts(type = "number")]
    pub added_at_ms: i64,
    /// From this time on the rule finds nothing. It stays listed until someone removes it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub expires_at_ms: Option<i64>,
}

impl ProactiveWatchRule {
    pub fn is_web(&self) -> bool {
        self.url.is_some()
    }

    pub fn expired_at(&self, now_ms: i64) -> bool {
        self.expires_at_ms.is_some_and(|end| end <= now_ms)
    }

    /// Whether the rule looks for anything now.
    pub fn active_at(&self, now_ms: i64) -> bool {
        !self.muted && !self.expired_at(now_ms)
    }
}

/// What kind of rule found an item.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ProactiveWatchKind {
    Keyword,
    Web,
}

/// The rule that found an item. A web item has the source kind `threads`, which every older reader knows, so
/// that a phone or a second machine without this field still reads the whole message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProactiveItemWatch {
    pub rule_id: String,
    pub kind: ProactiveWatchKind,
    /// The settings page of the app where a person changes the rule (`/settings/bots-channels#proactive-briefings`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub settings_deep_link: Option<String>,
}
