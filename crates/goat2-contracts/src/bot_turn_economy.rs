//! B-13 bot turn economy: opt-in fast replies (a quick message on a same-provider fast sibling
//! model) and the 1-hour prompt-cache keepwarm / expiry compaction policy, plus the read-only
//! status a bot thread's card shows while that policy is armed or after it stopped early.
//!
//! Every switch defaults off: a profile written before these fields reads as "off", and a host
//! that does not advertise `host_status.botTurnEconomy` never receives them from a client.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// Longest accepted [BotFastRoutingConfig::fast_model] slug, in characters.
pub const BOT_FAST_MODEL_MAX_CHARS: usize = 256;
/// Longest keepwarm window a bot may ask for, in minutes (24 h).
pub const BOT_KEEPWARM_MAX_WINDOW_MINUTES: u16 = 1_440;
/// The keepwarm window used when the policy is on without an explicit length (3 h).
pub const BOT_KEEPWARM_DEFAULT_WINDOW_MINUTES: u16 = 180;

/// `BotProfile.fastRouting`: opt-in fast replies. When [Self::enabled] is true, a person's quick
/// message (one the fast-tier classifier already marks as a quick message) may run on a faster
/// sibling model of the **same provider instance**, or on a lower reasoning effort of the bot's
/// own model. Absent or `enabled: false` (the default) keeps every reply on the bot's model.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BotFastRoutingConfig {
    #[serde(default)]
    pub enabled: bool,
    /// The fast model the person picked, a slug of the bot's own provider instance. Absent = the
    /// host picks the first fast-looking sibling model of that instance's catalog.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(length(min = 1, max = 256))]
    pub fast_model: Option<String>,
    /// When no fast sibling model fits, a quick message may run on the bot's own model at a lower
    /// reasoning effort (`low`, else `none`) when that model offers one. Default false.
    #[serde(default, skip_serializing_if = "crate::serde_util::is_false")]
    #[ts(as = "Option<bool>", optional)]
    pub allow_effort_downgrade: bool,
}

impl BotFastRoutingConfig {
    /// Checks the config a client sent (`update_bot.fastRouting`). The error is a sentence a
    /// person can act on.
    pub fn validate(&self) -> Result<(), String> {
        if let Some(model) = &self.fast_model {
            let trimmed = model.trim();
            if trimmed.is_empty() {
                return Err("The fast model needs a model name.".into());
            }
            if trimmed.len() != model.len() {
                return Err("The fast model name must not start or end with spaces.".into());
            }
            if model.chars().count() > BOT_FAST_MODEL_MAX_CHARS {
                return Err(format!(
                    "The fast model name is longer than {BOT_FAST_MODEL_MAX_CHARS} characters."
                ));
            }
        }
        Ok(())
    }
}

/// `BotProfile.cachePolicy`: the 1-hour prompt-cache policy of a bot's own chats. Absent (the
/// default) = off. Applies only to subscription sign-ins with the 1-hour cache; a metered API key
/// with the 5-minute cache is never pinged.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BotCachePolicyConfig {
    /// How long after the bot's last reply the host keeps the prompt cache warm (one small cached
    /// request about every 50 minutes, never with the person's text or tools). Absent = off;
    /// 1..=1440 minutes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(range(min = 1, max = 1440))]
    pub keepwarm_window_minutes: Option<u16>,
    /// When a large conversation (200k tokens or more) goes quiet, compact it once at 90% of the
    /// cache's 1-hour lifetime so the next reply does not pay for the whole context again.
    #[serde(default, skip_serializing_if = "crate::serde_util::is_false")]
    #[ts(as = "Option<bool>", optional)]
    pub expiry_compaction_enabled: bool,
}

impl BotCachePolicyConfig {
    /// Checks the policy a client sent (`update_bot.cachePolicy`).
    pub fn validate(&self) -> Result<(), String> {
        match self.keepwarm_window_minutes {
            Some(0) => Err(
                "The keepwarm window must be at least 1 minute (omit it to turn keepwarm off)."
                    .into(),
            ),
            Some(m) if m > BOT_KEEPWARM_MAX_WINDOW_MINUTES => Err(format!(
                "The keepwarm window is at most {BOT_KEEPWARM_MAX_WINDOW_MINUTES} minutes (24 hours)."
            )),
            _ => Ok(()),
        }
    }

    /// Whether any part of the policy is on.
    pub fn any_enabled(&self) -> bool {
        self.keepwarm_window_minutes.is_some() || self.expiry_compaction_enabled
    }
}

/// Checks the B-13 fields of one `update_bot` (absent ones are fine).
pub fn validate_turn_economy(
    fast: Option<&BotFastRoutingConfig>,
    cache: Option<&BotCachePolicyConfig>,
) -> Result<(), String> {
    fast.map_or(Ok(()), BotFastRoutingConfig::validate)?;
    cache.map_or(Ok(()), BotCachePolicyConfig::validate)
}

crate::open_enum! {
    /// [CacheKeepWarmStatus::state].
    pub enum CacheKeepWarmState => CacheKeepWarmStateKnown {
    /// Waiting for the next keepwarm request or the expiry compaction.
    Armed => "armed",
    /// The window ended as planned (its length passed, the compaction ran, or the person wrote
    /// again).
    Ended => "ended",
    /// The host stopped before the window's end; [CacheKeepWarmStatus::stopped_reason] says why.
    Stopped => "stopped",
    }
}

crate::open_enum! {
    /// [CacheKeepWarmStatus::action]: what the armed policy does.
    pub enum CacheLifecycleAction => CacheLifecycleActionKnown {
    /// A small cached request about every 50 minutes.
    Keepwarm => "keepwarm",
    /// One compaction at 90% of the cache lifetime.
    ExpiryCompaction => "expiry_compaction",
    }
}

crate::open_enum! {
    /// [CacheKeepWarmStatus::stopped_reason]: why the host stopped early.
    pub enum CacheKeepWarmStopReason => CacheKeepWarmStopReasonKnown {
    /// The wall clock went backwards while the host slept.
    ClockRegressionDetected => "clock_regression_detected",
    /// The machine slept, or a clock jumped, by more than a minute: the cache may already be gone.
    SleepOrClockDriftSkipped => "sleep_or_clock_drift_skipped",
    /// More than the cache's lifetime passed since the last cached request.
    CacheTtlExpired => "cache_ttl_expired",
    /// A keepwarm request found the cache cold (it wrote more than it read).
    PingWasCold => "ping_was_cold",
    /// The thread stayed busy through the one retry.
    BusyRetryExhausted => "busy_retry_exhausted",
    /// The host's shared keepwarm budget is used up for now.
    BudgetExhausted => "budget_exhausted",
    /// This provider's engine cannot send a cache-only request or compact on its own.
    EngineUnsupported => "engine_unsupported",
    /// The provider refused or failed the request.
    RequestFailed => "request_failed",
    }
}

/// Wire-only `ThreadCard.cacheKeepWarm`: the bot thread's 1-hour cache policy as this host
/// process runs it. Never stored; absent when the policy is off or nothing was armed since the
/// host started.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CacheKeepWarmStatus {
    pub state: CacheKeepWarmState,
    pub action: CacheLifecycleAction,
    /// Keepwarm requests sent in this window.
    pub pings_sent: u32,
    /// RFC 3339 time the keepwarm window ends; absent for expiry compaction.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub window_ends_at: Option<String>,
    /// RFC 3339 time of the next planned request while armed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub next_at: Option<String>,
    /// Why the host stopped early; present only when [Self::state] is `stopped`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub stopped_reason: Option<CacheKeepWarmStopReason>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn configs_default_off_and_round_trip() {
        let fast: BotFastRoutingConfig = serde_json::from_str("{}").unwrap();
        assert_eq!(fast, BotFastRoutingConfig::default());
        assert!(!fast.enabled);
        assert_eq!(
            serde_json::to_value(&fast).unwrap(),
            serde_json::json!({"enabled": false})
        );
        let cache: BotCachePolicyConfig = serde_json::from_str("{}").unwrap();
        assert!(!cache.any_enabled());
        let full = BotCachePolicyConfig {
            keepwarm_window_minutes: Some(360),
            expiry_compaction_enabled: true,
        };
        let json = serde_json::to_value(&full).unwrap();
        assert_eq!(
            json,
            serde_json::json!({"keepwarmWindowMinutes": 360, "expiryCompactionEnabled": true})
        );
        assert_eq!(
            serde_json::from_value::<BotCachePolicyConfig>(json).unwrap(),
            full
        );
    }

    #[test]
    fn validation_bounds() {
        let window = |m| {
            BotCachePolicyConfig {
                keepwarm_window_minutes: m,
                expiry_compaction_enabled: false,
            }
            .validate()
        };
        assert!(window(None).is_ok());
        assert!(window(Some(1)).is_ok());
        assert!(window(Some(BOT_KEEPWARM_MAX_WINDOW_MINUTES)).is_ok());
        assert!(window(Some(0)).is_err());
        assert!(window(Some(BOT_KEEPWARM_MAX_WINDOW_MINUTES + 1)).is_err());
        let fast = |m: &str| {
            BotFastRoutingConfig {
                enabled: true,
                fast_model: Some(m.into()),
                allow_effort_downgrade: false,
            }
            .validate()
        };
        assert!(fast("claude-haiku-4").is_ok());
        assert!(fast("").is_err());
        assert!(fast(" haiku").is_err());
        assert!(fast(&"a".repeat(BOT_FAST_MODEL_MAX_CHARS + 1)).is_err());
        let bad = BotCachePolicyConfig {
            keepwarm_window_minutes: Some(0),
            expiry_compaction_enabled: false,
        };
        assert!(validate_turn_economy(None, None).is_ok());
        assert!(validate_turn_economy(None, Some(&bad)).is_err());
        assert!(validate_turn_economy(Some(&BotFastRoutingConfig::default()), None).is_ok());
    }

    #[test]
    fn unknown_stop_reasons_from_a_newer_host_still_read() {
        let status: CacheKeepWarmStatus = serde_json::from_value(serde_json::json!({
            "state": "stopped", "action": "keepwarm", "pingsSent": 2, "stoppedReason": "future_reason"
        }))
        .unwrap();
        assert_eq!(status.stopped_reason.unwrap().as_str(), "future_reason");
    }
}
