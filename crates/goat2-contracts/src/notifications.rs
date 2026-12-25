//! Cross-surface notification policy and client presence wire/disk contracts.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// Default desktop idle threshold (seconds) before the person is treated as away.
pub const DEFAULT_AWAY_AFTER_SECS: u32 = 60;
/// Minimum allowed `away_after_secs`.
pub const MIN_AWAY_AFTER_SECS: u32 = 5;
/// Maximum allowed `away_after_secs` (1 hour).
pub const MAX_AWAY_AFTER_SECS: u32 = 3600;

/// Default hold window (seconds) before escalating a `needs_you` ask to mobile when a desktop
/// surface is actively focused.
pub const DEFAULT_HELD_ESCALATION_SECS: u32 = 30;
/// Maximum allowed `held_escalation_secs` (5 minutes).
pub const MAX_HELD_ESCALATION_SECS: u32 = 300;

/// Calm neutral placeholder used in place of sensitive message/ask previews when
/// `HostNotificationSettings::hide_previews` is enabled.
pub const REDACTED_NOTIFICATION_PREVIEW: &str = "New update from GOAT";

/// When finished turns notify across surfaces.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TurnCompleteNotificationMode {
    /// Never notify for turn completions.
    Off,
    /// Notify when the person is unfocused or away from the thread (default).
    #[default]
    Unfocused,
    /// Notify only for long-running turns (>= 60 s) when unfocused or away.
    LongOnly,
    /// Notify for finished turns on any thread not currently open on screen.
    Always,
}

/// When this computer's alerts go to the person's phone ([HostNotificationSettings::phone_delivery]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PhoneDelivery {
    /// Right away, also while the computer is on or in use.
    #[default]
    Always,
    /// Alerts wait while the person uses this computer and go out once they step away.
    WhenAway,
}

/// Which agents may produce notifications.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AgentNotificationScope {
    #[default]
    AllAgents,
    OwnedAgentsOnly,
}

/// Optional wall-clock quiet hours window.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct QuietHoursSettings {
    /// Whether quiet hours suppression is active.
    #[serde(default)]
    pub enabled: bool,
    /// Start wall-clock time in 24-hour `HH:MM` format (for example `"22:00"`).
    #[serde(default = "default_quiet_start")]
    pub start: String,
    /// End wall-clock time in 24-hour `HH:MM` format (for example `"08:00"`).
    /// When `start == end`, quiet hours fail open (inactive).
    #[serde(default = "default_quiet_end")]
    pub end: String,
    /// IANA timezone (for example `"America/New_York"`), `"UTC"`, `±HH:MM`, or `"local"` / `None`
    /// for the host's local timezone. Invalid values fail open (inactive).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub timezone: Option<String>,
}

fn default_quiet_start() -> String {
    "22:00".to_owned()
}

fn default_quiet_end() -> String {
    "08:00".to_owned()
}

impl Default for QuietHoursSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            start: default_quiet_start(),
            end: default_quiet_end(),
            timezone: None,
        }
    }
}

impl QuietHoursSettings {
    pub fn normalized(mut self) -> Self {
        self.start = self.start.trim().to_owned();
        self.end = self.end.trim().to_owned();
        self.timezone = self
            .timezone
            .map(|tz| tz.trim().to_owned())
            .filter(|tz| !tz.is_empty());
        self
    }
}

/// Host-owned cross-surface notification policy persisted in `<dataDir>/settings.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct HostNotificationSettings {
    /// Scope of agent notifications; absent keeps the existing all-agents behavior.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub agent_scope: Option<AgentNotificationScope>,
    /// Optional quiet hours window evaluated across host doorbell and desktop notifier.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub quiet_hours: Option<QuietHoursSettings>,
    /// Policy for finished-turn notifications across desktop and mobile.
    #[serde(default)]
    pub turn_complete_mode: TurnCompleteNotificationMode,
    /// When alerts go to the phone; absent means `always`. A host that knows this member always sends it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub phone_delivery: Option<PhoneDelivery>,
    /// The mirror of [Self::phone_delivery] for apps that predate it: true means `when_away`. A host always sends
    /// it; an app that writes [Self::phone_delivery] writes both.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub phone_only_when_away: Option<bool>,
    /// Seconds of desktop HID inactivity before treating the person as away (`5..=3600`).
    #[serde(default = "default_away_after_secs")]
    #[schemars(range(min = 5, max = 3600))]
    pub away_after_secs: u32,
    /// Seconds to hold a `needs_you` mobile push while a desktop window is actively focused
    /// (`0..=300`, `0` disables holding). Used only with `when_away`.
    #[serde(default = "default_held_escalation_secs")]
    #[schemars(range(min = 0, max = 300))]
    pub held_escalation_secs: u32,
    /// When `true` (default), `needs_you` asks bypass quiet hours.
    #[serde(default = "default_true")]
    pub mute_exempt_needs_you: bool,
    /// When `true`, redact sensitive message body/snippet previews from outbound push alerts and
    /// desktop notification banners while keeping thread routing and notification delivery intact
    /// (default `false`). Phones get no text at all and word the alert themselves.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(optional, as = "Option<bool>")]
    pub hide_previews: bool,
}

fn default_true() -> bool {
    true
}

fn default_away_after_secs() -> u32 {
    DEFAULT_AWAY_AFTER_SECS
}

fn default_held_escalation_secs() -> u32 {
    DEFAULT_HELD_ESCALATION_SECS
}

impl Default for HostNotificationSettings {
    fn default() -> Self {
        Self {
            agent_scope: None,
            quiet_hours: None,
            turn_complete_mode: TurnCompleteNotificationMode::default(),
            phone_delivery: Some(PhoneDelivery::Always),
            phone_only_when_away: Some(false),
            away_after_secs: DEFAULT_AWAY_AFTER_SECS,
            held_escalation_secs: DEFAULT_HELD_ESCALATION_SECS,
            mute_exempt_needs_you: true,
            hide_previews: false,
        }
    }
}

impl HostNotificationSettings {
    pub fn agent_scope(&self) -> AgentNotificationScope {
        self.agent_scope.unwrap_or_default()
    }

    pub fn phone_delivery(&self) -> PhoneDelivery {
        self.phone_delivery.unwrap_or_default()
    }

    fn with_delivery(mut self, delivery: PhoneDelivery) -> Self {
        self.phone_delivery = Some(delivery);
        self.phone_only_when_away = Some(delivery == PhoneDelivery::WhenAway);
        self
    }

    /// The settings as read from the settings file. A file from before [Self::phone_delivery] holds
    /// `phoneOnlyWhenAway: true` whether or not the person ever chose it, so it reads as `always`.
    pub fn loaded(self) -> Self {
        let delivery = self.phone_delivery();
        self.normalized().with_delivery(delivery)
    }

    /// An update from an app, against the settings it replaces. A pair that agrees is the app's choice. In a pair that
    /// disagrees an older app changed the mirror it knows and passed the other member through, so the mirror wins.
    /// An app that names neither leaves the delivery as it is.
    pub fn following(self, current: &Self) -> Self {
        let mirror = self.phone_only_when_away.map(|away| {
            if away {
                PhoneDelivery::WhenAway
            } else {
                PhoneDelivery::Always
            }
        });
        let delivery = mirror
            .or(self.phone_delivery)
            .unwrap_or_else(|| current.phone_delivery());
        self.normalized().with_delivery(delivery)
    }

    /// Bounds only: whether the delivery members were there is still visible afterwards.
    pub fn normalized(mut self) -> Self {
        self.quiet_hours = self.quiet_hours.map(QuietHoursSettings::normalized);
        self.away_after_secs = self
            .away_after_secs
            .clamp(MIN_AWAY_AFTER_SECS, MAX_AWAY_AFTER_SECS);
        self.held_escalation_secs = self.held_escalation_secs.min(MAX_HELD_ESCALATION_SECS);
        self
    }
}

/// Client surface category carried by `ClientFrame::SetClientPresence`.
/// Paired phone sockets are always forced to `Mobile` on the host regardless of the frame value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ClientSurfaceKind {
    Desktop,
    Web,
    Mobile,
}

/// Why the host tells every surface to drop a notification (`HostFrame::NotificationDismissed`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum NotificationDismissReason {
    /// A pending request was answered, settled or cancelled (on any surface or by the agent).
    RequestResolved,
    /// The person read the thread on some surface (its read mark moved forward).
    ThreadRead,
}

/// Capability in `phone_hello`: the host decides phone alerts itself and sends each one it lets through to the
/// phone's live socket (`HostFrame::PhoneAlert`), whether or not it also reached the push relay.
pub const PHONE_ALERTS_CAPABILITY: &str = "phone_alerts/1";

#[cfg(test)]
mod agent_scope_tests {
    use super::*;

    #[test]
    fn agent_scope_defaults_and_round_trips() {
        let old: HostNotificationSettings = serde_json::from_str("{}").unwrap();
        assert_eq!(old.agent_scope(), AgentNotificationScope::AllAgents);
        let settings: HostNotificationSettings =
            serde_json::from_str(r#"{"agentScope":"owned_agents_only"}"#).unwrap();
        assert_eq!(
            settings.agent_scope(),
            AgentNotificationScope::OwnedAgentsOnly
        );
        assert_eq!(
            serde_json::to_value(settings).unwrap()["agentScope"],
            "owned_agents_only"
        );
    }

    #[test]
    fn a_file_from_before_phone_delivery_loads_as_always() {
        for raw in [
            r#"{"phoneOnlyWhenAway":true}"#,
            r#"{"phoneOnlyWhenAway":false}"#,
            "{}",
        ] {
            let read: HostNotificationSettings = serde_json::from_str(raw).unwrap();
            let loaded = read.loaded();
            assert_eq!(loaded.phone_delivery(), PhoneDelivery::Always, "{raw}");
            let sent = serde_json::to_value(&loaded).unwrap();
            assert_eq!(sent["phoneDelivery"], "always");
            assert_eq!(sent["phoneOnlyWhenAway"], false);
        }
        let chosen: HostNotificationSettings =
            serde_json::from_str(r#"{"phoneDelivery":"when_away","phoneOnlyWhenAway":true}"#)
                .unwrap();
        assert_eq!(chosen.loaded().phone_delivery(), PhoneDelivery::WhenAway);
    }

    #[test]
    fn an_update_keeps_what_an_app_did_not_name_and_follows_an_older_apps_mirror() {
        use PhoneDelivery::{Always, WhenAway};
        let current = |delivery| HostNotificationSettings::default().with_delivery(delivery);
        for (was, update, becomes) in [
            // Neither member: unchanged.
            (Always, "{}", Always),
            (WhenAway, "{}", WhenAway),
            // A new app writes both.
            (
                Always,
                r#"{"phoneDelivery":"when_away","phoneOnlyWhenAway":true}"#,
                WhenAway,
            ),
            (
                WhenAway,
                r#"{"phoneDelivery":"always","phoneOnlyWhenAway":false}"#,
                Always,
            ),
            // An app from before the member.
            (Always, r#"{"phoneOnlyWhenAway":true}"#, WhenAway),
            (WhenAway, r#"{"phoneOnlyWhenAway":false}"#, Always),
            // An older app passes on a member it does not know, stale or not.
            (
                WhenAway,
                r#"{"phoneDelivery":"always","phoneOnlyWhenAway":true}"#,
                WhenAway,
            ),
            (
                WhenAway,
                r#"{"phoneDelivery":"when_away","phoneOnlyWhenAway":false}"#,
                Always,
            ),
            (Always, r#"{"phoneDelivery":"when_away"}"#, WhenAway),
        ] {
            let update_: HostNotificationSettings = serde_json::from_str(update).unwrap();
            let next = update_.following(&current(was));
            assert_eq!(next.phone_delivery(), becomes, "{was:?} + {update}");
            assert_eq!(next.phone_only_when_away, Some(becomes == WhenAway));
        }
    }

    #[test]
    fn hide_previews_defaults_false_omits_when_false_and_round_trips_true() {
        let old: HostNotificationSettings = serde_json::from_str("{}").unwrap();
        assert!(!old.hide_previews);
        let serialized_default = serde_json::to_value(&old).unwrap();
        assert!(serialized_default.get("hidePreviews").is_none());

        let enabled: HostNotificationSettings =
            serde_json::from_str(r#"{"hidePreviews":true}"#).unwrap();
        assert!(enabled.hide_previews);
        let serialized_enabled = serde_json::to_value(&enabled).unwrap();
        assert_eq!(serialized_enabled["hidePreviews"], true);
    }
}

/// What a phone alert is about (the push doorbell kinds that alert; a silent dismiss is never one).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PhoneAlertKind {
    NeedsYou,
    BotReply,
    TurnCompleted,
    TurnFailed,
}

crate::open_enum! {
    /// What an alert is about beyond its [PhoneAlertKind]: the kind of a request, or why a run ended. The phone words
    /// it in its own language. A phone treats a value it does not know as absent.
    pub enum PhoneAlertDetail {
    Approval => "approval",
    Question => "question",
    Decision => "decision",
    Signin => "signin",
    Secret => "secret",
    Handoff => "handoff",
    Resend => "resend",
    UsageLimit => "usage_limit",
    Auth => "auth",
    Network => "network",
    Crashed => "crashed",
    Stalled => "stalled",
    }
}
