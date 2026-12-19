//! Wire contracts for app event triggers: a routine that runs when something happens in a
//! connected app (an email arrives, a chat message is posted, a repository changes).

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// Where an app event comes from.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, TS, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum AppEventProvider {
    /// Inbound email through a gateway webhook endpoint (an email relay).
    Email,
    Slack,
    Discord,
    Telegram,
    /// Repository events through a gateway webhook endpoint (instant).
    Github,
    /// An external bot sidecar slot on this host.
    Sidecar,
    /// A connected app connector.
    Connector,
}

impl AppEventProvider {
    /// Every provider, in display order.
    pub const ALL: [Self; 7] = [
        Self::Email,
        Self::Slack,
        Self::Discord,
        Self::Telegram,
        Self::Github,
        Self::Sidecar,
        Self::Connector,
    ];

    /// The snake_case wire name.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Email => "email",
            Self::Slack => "slack",
            Self::Discord => "discord",
            Self::Telegram => "telegram",
            Self::Github => "github",
            Self::Sidecar => "sidecar",
            Self::Connector => "connector",
        }
    }
}

/// How events reach this host. Hosts offer `push` (events arrive as they happen); `poll` is
/// reserved for polled sources and is refused on save until a host offers one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AppEventTransport {
    Push,
    Poll,
}

/// Provider-specific filters of an app event trigger. Every field is optional; a field that does
/// not apply to the provider is refused when the routine is saved.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AppEventSourceConfig {
    /// Email: senders allowed to trigger (`alice@example.com` or `@example.com`). Empty or
    /// omitted: the routine's rule file under the data folder is used; no rule rejects every email.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(length(max = 32))]
    pub allowed_senders: Option<Vec<String>>,
    /// Email: only mail sent to this address.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(length(max = 256))]
    pub recipient_filter: Option<String>,
    /// Email: only subjects containing this text (case-insensitive).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(length(max = 256))]
    pub subject_contains: Option<String>,
    /// Email: the bot's own address; mail from it never triggers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(length(max = 256))]
    pub self_address: Option<String>,
    /// Email: only mail whose sender authentication the relay attested inside a signed request.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub require_verified_auth: Option<bool>,
    /// Chat: only these channel or chat ids. Omitted: every channel the connection may read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(length(max = 32))]
    pub channel_ids: Option<Vec<String>>,
    /// Chat: only messages containing one of these words (case-insensitive).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(length(max = 32))]
    pub keywords: Option<Vec<String>>,
    /// Chat: only reactions with one of these emoji names.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(length(max = 32))]
    pub emoji: Option<Vec<String>>,
    /// GitHub: only these `owner/repo` repositories.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(length(max = 32))]
    pub repositories: Option<Vec<String>>,
    /// GitHub: only these branches (push and pull request base).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(length(max = 32))]
    pub branches: Option<Vec<String>>,
    /// GitHub: `push` (gateway webhook, instant). Omitted: push.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub transport: Option<AppEventTransport>,
}

/// One connection that can trigger app event routines on this host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AppEventCatalogItem {
    pub provider: AppEventProvider,
    pub connection_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub account_id: Option<String>,
    /// Human label of the connection (workspace, bot handle, endpoint or repository).
    pub label: String,
    /// Event types this connection produces, such as `message` or `pull_request`.
    pub event_types: Vec<String>,
    pub transport: AppEventTransport,
    pub available: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub unavailable_reason: Option<String>,
}

/// What happened to one app event for one routine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AppEventAttemptOutcome {
    /// A run started for this event.
    Started,
    /// The event joined a run that was already waiting (coalesced).
    Joined,
    /// The routine's filters did not match.
    Filtered,
    /// The same event was seen before.
    Duplicate,
    /// Nothing ran on purpose (a gate script said there was nothing to do, or a source overflow).
    Skipped,
    /// Refused: sender not allowed, unverified, loop guard, or permission revoked before the run.
    Rejected,
    /// The run could not be started.
    Failed,
}

/// One recorded app event attempt of a routine (newest first, at most 200 per routine).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AppEventAttemptView {
    pub id: String,
    pub task_id: String,
    pub provider: AppEventProvider,
    pub event_type: String,
    pub received_at: String,
    pub outcome: AppEventAttemptOutcome,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub firing_id: Option<String>,
    /// A short redacted summary of the event (sender and first words), never the full text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub summary: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_wire_names_round_trip() {
        for provider in AppEventProvider::ALL {
            let json = serde_json::to_string(&provider).unwrap();
            assert_eq!(json, format!("\"{}\"", provider.as_str()));
            let back: AppEventProvider = serde_json::from_str(&json).unwrap();
            assert_eq!(back, provider);
        }
    }

    #[test]
    fn source_config_denies_unknown_fields() {
        let err = serde_json::from_value::<AppEventSourceConfig>(serde_json::json!({"nope": 1}));
        assert!(err.is_err());
        let ok: AppEventSourceConfig =
            serde_json::from_value(serde_json::json!({"allowedSenders": ["@example.com"]}))
                .unwrap();
        assert_eq!(
            ok.allowed_senders.as_deref(),
            Some(&["@example.com".to_owned()][..])
        );
    }
}
