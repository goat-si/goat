//! Wire and settings contracts for Proactive Bot Activity Memory, Morning Briefings,
//! Contextual Nudges, and human-confirmed channel Draft Replies.

use std::fmt;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

mod sources;
mod watches;
pub use sources::{
    ProactiveChannelAddedBy, ProactiveSourceKind, ProactiveSourcesSettings, ProactiveWatchedChannel,
};
pub use watches::{
    MAX_PROACTIVE_WATCH_TERM_CHARS, MAX_PROACTIVE_WATCH_TERMS, MAX_PROACTIVE_WATCHES,
    MAX_PROACTIVE_WEB_WATCHES, ProactiveItemWatch, ProactiveWatchKind, ProactiveWatchRule,
};

/// Default local wall-clock time for the Morning Briefing (`"08:30"`).
pub const DEFAULT_MORNING_BRIEFING_TIME: &str = "08:30";
/// Default daily proactive token/work budget.
pub const DEFAULT_PROACTIVE_DAILY_TOKEN_BUDGET: u32 = 50_000;
/// Minimum allowed daily proactive token/work budget.
pub const MIN_PROACTIVE_DAILY_TOKEN_BUDGET: u32 = 5_000;
/// Maximum allowed daily proactive token/work budget.
pub const MAX_PROACTIVE_DAILY_TOKEN_BUDGET: u32 = 500_000;
/// Default minimum cooldown (minutes) between contextual nudges from the same source.
pub const DEFAULT_PROACTIVE_NUDGE_COOLDOWN_MINUTES: u16 = 30;
/// Minimum allowed nudge cooldown (minutes).
pub const MIN_PROACTIVE_NUDGE_COOLDOWN_MINUTES: u16 = 5;
/// Maximum allowed nudge cooldown (minutes, 24 hours).
pub const MAX_PROACTIVE_NUDGE_COOLDOWN_MINUTES: u16 = 1_440;
/// Maximum opt-in channel IDs per messenger platform.
pub const MAX_PROACTIVE_CHANNEL_IDS: usize = 50;
/// Maximum remembered removals across both messenger platforms.
pub const MAX_PROACTIVE_REMOVED_CHANNELS: usize = 200;
/// Maximum muted repo, project, or channel entries per list.
pub const MAX_PROACTIVE_MUTED_ENTRIES: usize = 200;

/// Overall proactivity dial controlling briefings and contextual nudges.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ProactiveLevel {
    /// No proactive harvests, briefings, or nudges.
    Off,
    /// Scheduled morning briefings only; no mid-day contextual nudges.
    BriefingsOnly,
    /// Morning briefings plus high-signal contextual nudges (default when enabled).
    #[default]
    Balanced,
    /// Morning briefings plus broader contextual nudges.
    Proactive,
}

/// Where a proactive briefing appears.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ProactiveDeliveryMode {
    /// A message in the main bot chat, with the structured card for its sources.
    #[default]
    ChatAndCard,
    /// The structured card alone.
    CardOnly,
}

impl ProactiveDeliveryMode {
    fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

/// Host-persisted Proactive Bot Activity Memory & Briefing configuration (`HostSettings.proactive_bot`).
/// Classified person-only in `SETTINGS_ACCESS` and [crate::CONTROL_REGISTRY].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProactiveBotSettings {
    /// Master switch (default true). Off means no background work, no database and no model call.
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// Where a briefing appears. Left off the wire at its default.
    #[serde(default, skip_serializing_if = "ProactiveDeliveryMode::is_default")]
    #[ts(optional, as = "Option<ProactiveDeliveryMode>")]
    pub delivery_mode: ProactiveDeliveryMode,
    /// Proactivity dial (`off` | `briefings_only` | `balanced` | `proactive`).
    #[serde(default)]
    pub proactivity_level: ProactiveLevel,
    /// Whether the scheduled Morning Briefing is active when `enabled` is true.
    #[serde(default = "default_true")]
    pub morning_briefing_enabled: bool,
    /// Morning briefing wall-clock time in 24-hour `HH:MM` format (default `"08:30"`).
    #[serde(default = "default_morning_briefing_time")]
    pub morning_briefing_time: String,
    /// Days of the week for the Morning Briefing (`0` = Sunday .. `6` = Saturday; default Mon-Fri `[1,2,3,4,5]`).
    #[serde(default = "default_weekdays")]
    #[schemars(length(max = 7))]
    pub morning_briefing_weekdays: Vec<u8>,
    /// Optional IANA timezone (for example `"Asia/Seoul"`), `"UTC"`, or absent for host local timezone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub timezone: Option<String>,
    /// Whether event-driven contextual nudges may fire outside quiet hours.
    #[serde(default = "default_true")]
    pub contextual_nudges_enabled: bool,
    /// Indefinite pause freeze across all proactive harvests and deliveries.
    #[serde(default)]
    pub paused: bool,
    /// Optional temporary pause/snooze deadline (Unix epoch ms).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub paused_until_ms: Option<i64>,
    /// Per-source opt-ins and channel allowlists.
    #[serde(default)]
    pub sources: ProactiveSourcesSettings,
    /// Muted GitHub repositories (`owner/repo`).
    #[serde(default)]
    #[schemars(length(max = 200))]
    pub muted_repos: Vec<String>,
    /// Muted channel identifiers (`slack:<channelId>` or `discord:<channelId>`).
    #[serde(default)]
    #[schemars(length(max = 200))]
    pub muted_channels: Vec<String>,
    /// Muted local project IDs.
    #[serde(default)]
    #[schemars(length(max = 200))]
    pub muted_projects: Vec<String>,
    /// Daily token/work cap across all proactive harvest cycles (`5_000..=500_000`, default `50_000`).
    #[serde(default = "default_daily_token_budget")]
    pub daily_token_budget: u32,
    /// Minimum cooldown in minutes between contextual nudges from the same source (`5..=1440`, default `30`).
    #[serde(default = "default_nudge_cooldown_minutes")]
    pub nudge_cooldown_minutes: u16,
}

impl Default for ProactiveBotSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            delivery_mode: ProactiveDeliveryMode::ChatAndCard,
            proactivity_level: ProactiveLevel::Balanced,
            morning_briefing_enabled: true,
            morning_briefing_time: default_morning_briefing_time(),
            morning_briefing_weekdays: default_weekdays(),
            timezone: None,
            contextual_nudges_enabled: true,
            paused: false,
            paused_until_ms: None,
            sources: ProactiveSourcesSettings::default(),
            muted_repos: Vec::new(),
            muted_channels: Vec::new(),
            muted_projects: Vec::new(),
            daily_token_budget: DEFAULT_PROACTIVE_DAILY_TOKEN_BUDGET,
            nudge_cooldown_minutes: DEFAULT_PROACTIVE_NUDGE_COOLDOWN_MINUTES,
        }
    }
}

impl ProactiveBotSettings {
    /// Normalize and clamp bounds safely without losing valid user entries.
    pub fn normalized(mut self) -> Self {
        self.morning_briefing_time = {
            let trimmed = self.morning_briefing_time.trim();
            if valid_hh_mm(trimmed) {
                trimmed.to_owned()
            } else {
                default_morning_briefing_time()
            }
        };
        self.morning_briefing_weekdays.retain(|d| *d <= 6);
        self.morning_briefing_weekdays.sort_unstable();
        self.morning_briefing_weekdays.dedup();
        self.timezone = self
            .timezone
            .map(|tz| tz.trim().to_owned())
            .filter(|tz| !tz.is_empty());
        self.sources.slack_channel_ids =
            dedup_trimmed(self.sources.slack_channel_ids, MAX_PROACTIVE_CHANNEL_IDS);
        self.sources.discord_channel_ids =
            dedup_trimmed(self.sources.discord_channel_ids, MAX_PROACTIVE_CHANNEL_IDS);
        self.sources.settle_channels();
        self.muted_repos = dedup_trimmed(self.muted_repos, MAX_PROACTIVE_MUTED_ENTRIES);
        self.muted_channels = dedup_trimmed(self.muted_channels, MAX_PROACTIVE_MUTED_ENTRIES);
        self.muted_projects = dedup_trimmed(self.muted_projects, MAX_PROACTIVE_MUTED_ENTRIES);
        self.daily_token_budget = self.daily_token_budget.clamp(
            MIN_PROACTIVE_DAILY_TOKEN_BUDGET,
            MAX_PROACTIVE_DAILY_TOKEN_BUDGET,
        );
        self.nudge_cooldown_minutes = self.nudge_cooldown_minutes.clamp(
            MIN_PROACTIVE_NUDGE_COOLDOWN_MINUTES,
            MAX_PROACTIVE_NUDGE_COOLDOWN_MINUTES,
        );
        self
    }

    /// These settings as the next state after `before`. A client sends the whole object and may not
    /// know every field, so details it left out stay, a channel that left a list is remembered as
    /// removed, and a changed list or a source switched off counts as a choice. The watch rules always stay
    /// as they were: they change one by one, never with a whole, possibly old, object.
    pub fn following(self, before: &Self) -> Self {
        let mut next = self.normalized();
        let was = &before.sources;
        let mut removed = was.removed_channels.clone();
        removed.append(&mut next.sources.removed_channels);
        let mut chosen = was.channels_chosen.clone();
        chosen.append(&mut next.sources.channels_chosen);
        for source in ProactiveSourceKind::CHANNEL_SOURCES {
            let gone: Vec<String> = was
                .channel_ids(source)
                .iter()
                .filter(|id| !next.sources.lists(source, id))
                .filter_map(|id| source.channel_key(id))
                .collect();
            let came = next
                .sources
                .channel_ids(source)
                .iter()
                .any(|id| !was.lists(source, id));
            let stopped = was.is_on(source) && !next.sources.is_on(source);
            if came || !gone.is_empty() || stopped {
                chosen.push(source);
            }
            if stopped {
                removed.extend(source.channel_key(""));
            }
            // Removed again counts as the newest removal.
            removed.retain(|key| !gone.contains(key));
            removed.extend(gone);
        }
        next.sources.removed_channels = removed;
        next.sources.channels_chosen = chosen;
        next.sources.channels.extend(was.channels.iter().cloned());
        next.sources.settle_channels();
        next.sources.watches = was.watches.clone();
        next
    }

    /// Whether a Slack or Discord channel is read now: listed, its source on, and not muted.
    pub fn reads_channel(&self, source: ProactiveSourceKind, id: &str) -> bool {
        self.sources.is_on(source)
            && self.sources.lists(source, id)
            && source
                .channel_key(id)
                .is_some_and(|key| !self.muted_channels.contains(&key))
    }

    /// Strict validation for explicit user updates.
    pub fn validate(&self) -> Result<(), String> {
        if !valid_hh_mm(self.morning_briefing_time.trim()) {
            return Err("morningBriefingTime must be a valid 24-hour HH:MM time".into());
        }
        if self.morning_briefing_weekdays.iter().any(|d| *d > 6) {
            return Err("morningBriefingWeekdays entries must be in 0..=6".into());
        }
        if self.sources.slack_channel_ids.len() > MAX_PROACTIVE_CHANNEL_IDS {
            return Err(format!(
                "slackChannelIds may list at most {MAX_PROACTIVE_CHANNEL_IDS} channels"
            ));
        }
        if self.sources.discord_channel_ids.len() > MAX_PROACTIVE_CHANNEL_IDS {
            return Err(format!(
                "discordChannelIds may list at most {MAX_PROACTIVE_CHANNEL_IDS} channels"
            ));
        }
        for id in &self.sources.discord_channel_ids {
            let trimmed = id.trim();
            if trimmed.is_empty()
                || trimmed.len() > 32
                || !trimmed.bytes().all(|b| b.is_ascii_digit())
            {
                return Err(format!(
                    "discordChannelIds entry '{trimmed}' must be a numeric channel snowflake"
                ));
            }
        }
        if self.muted_repos.len() > MAX_PROACTIVE_MUTED_ENTRIES
            || self.muted_channels.len() > MAX_PROACTIVE_MUTED_ENTRIES
            || self.muted_projects.len() > MAX_PROACTIVE_MUTED_ENTRIES
        {
            return Err(format!(
                "muted source lists may contain at most {MAX_PROACTIVE_MUTED_ENTRIES} entries"
            ));
        }
        Ok(())
    }

    /// Whether proactive execution is currently paused at `now_ms`.
    pub fn is_paused_at(&self, now_ms: i64) -> bool {
        self.paused || self.paused_until_ms.is_some_and(|until| now_ms < until)
    }
}

fn default_true() -> bool {
    true
}

fn default_morning_briefing_time() -> String {
    DEFAULT_MORNING_BRIEFING_TIME.to_owned()
}

fn default_weekdays() -> Vec<u8> {
    vec![1, 2, 3, 4, 5]
}

fn default_daily_token_budget() -> u32 {
    DEFAULT_PROACTIVE_DAILY_TOKEN_BUDGET
}

fn default_nudge_cooldown_minutes() -> u16 {
    DEFAULT_PROACTIVE_NUDGE_COOLDOWN_MINUTES
}

fn valid_hh_mm(value: &str) -> bool {
    let bytes = value.as_bytes();
    if bytes.len() != 5 || bytes[2] != b':' {
        return false;
    }
    let Ok(hour) = value[0..2].parse::<u8>() else {
        return false;
    };
    let Ok(min) = value[3..5].parse::<u8>() else {
        return false;
    };
    hour < 24 && min < 60
}

fn dedup_trimmed(items: Vec<String>, cap: usize) -> Vec<String> {
    let mut out = Vec::with_capacity(items.len().min(cap));
    for raw in items {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        if !out.iter().any(|existing: &String| existing == trimmed) {
            out.push(trimmed.to_owned());
            if out.len() >= cap {
                break;
            }
        }
    }
    out
}

/// Kind of surfaced proactive card.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ProactiveBriefingKind {
    MorningBriefing,
    ContextualNudge,
}

/// What triggered a proactive harvest or briefing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ProactiveTriggerKind {
    Schedule,
    Event,
    Manual,
}

/// Urgency tier assigned to an activity delta.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, TS, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum ProactiveUrgencyTier {
    Silent,
    Digest,
    Nudge,
    Interrupt,
}

/// Lifecycle status of a surfaced briefing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ProactiveBriefingStatus {
    Unread,
    Read,
    Dismissed,
}

/// External messenger target for a human-confirmed draft reply.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ProactiveDraftPlatform {
    Slack,
    Discord,
}

/// One-shot delivery status for a channel reply draft.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ProactiveDraftStatus {
    Pending,
    Sending,
    Enqueued,
    Sent,
    Ambiguous,
    Failed,
    Discarded,
}

/// One actionable item inside a Morning Briefing or Contextual Nudge.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProactiveBriefingItem {
    /// Stable deduplication key (`<kind>:<entity_id>:<state_hash>`).
    pub cause_key: String,
    pub source_kind: ProactiveSourceKind,
    pub urgency: ProactiveUrgencyTier,
    pub title: String,
    pub summary: String,
    /// Human-readable origin label (for example `owner/repo #42` or `#eng-releases`).
    pub source_label: String,
    /// Source key used for 1-click mute (project ID, `owner/repo`, `slack:<id>`, `discord:<id>`).
    pub mute_source_id: String,
    #[ts(type = "number")]
    pub updated_at_ms: i64,
    /// Optional local thread to open in 1 click.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub thread_id: Option<String>,
    /// Optional GitHub PR or issue URL to open in 1 click.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub external_url: Option<String>,
    /// Optional repository (`owner/repo`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub repo: Option<String>,
    /// Optional local project ID.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub project_id: Option<String>,
    /// Optional private draft reply ID attached to this passive channel item.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub draft_id: Option<String>,
    /// Short explanation shown in the Provenance Drawer ("Why this surfaced").
    pub why_surfaced: String,
    /// The watch rule that found it, when only a rule did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub watch: Option<ProactiveItemWatch>,
}

/// Transparent receipt explaining why a briefing fired and what it covered.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProactiveProvenance {
    pub trigger_kind: ProactiveTriggerKind,
    pub firing_id: String,
    #[ts(type = "number")]
    pub evaluated_at_ms: i64,
    pub timezone: String,
    #[serde(default)]
    pub sources_scanned: Vec<String>,
    #[serde(default)]
    pub incomplete_sources: Vec<String>,
    pub token_cost_est: u32,
    #[serde(default)]
    pub late_catch_up: bool,
}

/// A persisted Morning Briefing or Contextual Nudge delivered privately to the owner.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProactiveBriefing {
    pub id: String,
    pub bot_id: String,
    pub kind: ProactiveBriefingKind,
    pub trigger_kind: ProactiveTriggerKind,
    pub firing_id: String,
    #[ts(type = "number")]
    pub created_at_ms: i64,
    pub title: String,
    pub summary: String,
    pub items: Vec<ProactiveBriefingItem>,
    pub provenance: ProactiveProvenance,
    pub status: ProactiveBriefingStatus,
    pub token_cost_est: u32,
}

/// Owner-private draft reply for a passive Slack or Discord channel signal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProactiveDraft {
    pub id: String,
    pub briefing_id: String,
    pub platform: ProactiveDraftPlatform,
    pub connection_id: String,
    pub channel_id: String,
    pub channel_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub thread_ts: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub reply_to_message_id: Option<String>,
    pub author_label: String,
    pub source_excerpt: String,
    pub draft_text: String,
    pub status: ProactiveDraftStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub external_message_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub error_message: Option<String>,
    #[ts(type = "number")]
    pub created_at_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub spent_at_ms: Option<i64>,
}

/// Short-lived server-minted approval challenge binding human confirmation to one draft send.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProactiveDraftApprovalChallenge {
    pub draft_id: String,
    pub approval_nonce: String,
    #[ts(type = "number")]
    pub expires_at_ms: i64,
    pub channel_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub thread_ts: Option<String>,
}

/// Quiet health audit outcome recorded for every harvest or scheduled tick.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ProactiveAuditOutcome {
    Surfaced,
    NothingToDo,
    DeferredQuietHours,
    Paused,
    BudgetPaused,
    MissedBeyondGrace,
    PoolNotPrimary,
    ConflictSkipped,
    Error,
}

/// One row in the quiet proactive health audit log.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProactiveAuditEntry {
    #[ts(type = "number")]
    pub id: i64,
    pub bot_id: String,
    pub run_kind: ProactiveBriefingKind,
    pub trigger_kind: ProactiveTriggerKind,
    pub outcome: ProactiveAuditOutcome,
    pub token_cost_est: u32,
    #[serde(default)]
    pub sources: Vec<String>,
    pub detail: String,
    #[ts(type = "number")]
    pub created_at_ms: i64,
}

/// Compact live status snapshot broadcast over `HostFrame::ProactiveChanged`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProactiveStatusSnapshot {
    pub enabled: bool,
    pub paused: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub paused_until_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub next_briefing_at_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub last_run_at_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub last_outcome: Option<ProactiveAuditOutcome>,
    pub unread_briefings: u32,
    pub pending_drafts: u32,
    pub daily_tokens_used: u32,
    pub daily_token_budget: u32,
    pub discord_token_configured: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub latest_briefing: Option<ProactiveBriefing>,
}

/// Unified client operation enum carried inside `ClientFrame::ProactiveAction`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(
    tag = "action",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum ProactiveAction {
    GetStatus,
    ListBriefings {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        limit: Option<u32>,
    },
    RunNow {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        force_include_recent: Option<bool>,
    },
    DismissBriefing {
        briefing_id: String,
    },
    MarkBriefingRead {
        briefing_id: String,
    },
    SnoozeItem {
        cause_key: String,
        #[ts(type = "number")]
        until_ms: i64,
    },
    MuteSource {
        kind: ProactiveSourceKind,
        source_id: String,
        muted: bool,
    },
    /// Starts to look out for words in the watched channels, or for news at a web address.
    AddWatch {
        #[serde(default)]
        terms: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        url: Option<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        #[ts(optional, as = "Option<Vec<String>>")]
        channels: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional, type = "number")]
        expires_at_ms: Option<i64>,
    },
    SetWatchMuted {
        watch_id: String,
        muted: bool,
    },
    RemoveWatch {
        watch_id: String,
    },
    PrepareDraftSend {
        draft_id: String,
    },
    SendDraft {
        draft_id: String,
        approval_nonce: String,
        expected_channel_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        expected_thread_ts: Option<String>,
        text: String,
        approved_text_sha256: String,
    },
    DiscardDraft {
        draft_id: String,
    },
    /// Write-only Discord passive reader bot token (`None` clears the stored secret).
    UpdateDiscordToken {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        token: Option<String>,
    },
    ListAudit {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        limit: Option<u32>,
    },
}

impl fmt::Debug for ProactiveAction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::GetStatus => write!(f, "GetStatus"),
            Self::ListBriefings { limit } => f
                .debug_struct("ListBriefings")
                .field("limit", limit)
                .finish(),
            Self::RunNow {
                force_include_recent,
            } => f
                .debug_struct("RunNow")
                .field("force_include_recent", force_include_recent)
                .finish(),
            Self::DismissBriefing { briefing_id } => f
                .debug_struct("DismissBriefing")
                .field("briefing_id", briefing_id)
                .finish(),
            Self::MarkBriefingRead { briefing_id } => f
                .debug_struct("MarkBriefingRead")
                .field("briefing_id", briefing_id)
                .finish(),
            Self::SnoozeItem {
                cause_key,
                until_ms,
            } => f
                .debug_struct("SnoozeItem")
                .field("cause_key", cause_key)
                .field("until_ms", until_ms)
                .finish(),
            Self::MuteSource {
                kind,
                source_id,
                muted,
            } => f
                .debug_struct("MuteSource")
                .field("kind", kind)
                .field("source_id", source_id)
                .field("muted", muted)
                .finish(),
            // What a person watches is theirs: no words or address in a log.
            Self::AddWatch { terms, url, .. } => f
                .debug_struct("AddWatch")
                .field("terms", &terms.len())
                .field("web", &url.is_some())
                .finish_non_exhaustive(),
            Self::SetWatchMuted { watch_id, muted } => f
                .debug_struct("SetWatchMuted")
                .field("watch_id", watch_id)
                .field("muted", muted)
                .finish(),
            Self::RemoveWatch { watch_id } => f
                .debug_struct("RemoveWatch")
                .field("watch_id", watch_id)
                .finish(),
            Self::PrepareDraftSend { draft_id } => f
                .debug_struct("PrepareDraftSend")
                .field("draft_id", draft_id)
                .finish(),
            Self::SendDraft {
                draft_id,
                expected_channel_id,
                expected_thread_ts,
                approved_text_sha256,
                ..
            } => f
                .debug_struct("SendDraft")
                .field("draft_id", draft_id)
                .field("approval_nonce", &"[redacted]")
                .field("expected_channel_id", expected_channel_id)
                .field("expected_thread_ts", expected_thread_ts)
                .field("approved_text_sha256", approved_text_sha256)
                .finish(),
            Self::DiscardDraft { draft_id } => f
                .debug_struct("DiscardDraft")
                .field("draft_id", draft_id)
                .finish(),
            Self::UpdateDiscordToken { token } => f
                .debug_struct("UpdateDiscordToken")
                .field("token", &token.as_ref().map(|_| "[redacted]"))
                .finish(),
            Self::ListAudit { limit } => f.debug_struct("ListAudit").field("limit", limit).finish(),
        }
    }
}

/// Response payload returned inside `CommandValue.proactive`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProactiveActionResult {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub status: Option<ProactiveStatusSnapshot>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub briefings: Option<Vec<ProactiveBriefing>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub drafts: Option<Vec<ProactiveDraft>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub draft_challenge: Option<ProactiveDraftApprovalChallenge>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub draft: Option<ProactiveDraft>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub audit: Option<Vec<ProactiveAuditEntry>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub run_outcome: Option<ProactiveAuditOutcome>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub message: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_settings_are_on_with_channels_opt_in() {
        let cfg = ProactiveBotSettings::default();
        assert!(cfg.enabled);
        assert_eq!(cfg.proactivity_level, ProactiveLevel::Balanced);
        let wire = serde_json::to_value(&cfg).unwrap();
        assert_eq!(wire["enabled"], true);
        assert!(wire.get("deliveryMode").is_none());
        let absent: ProactiveBotSettings = serde_json::from_str("{}").unwrap();
        assert_eq!(absent, cfg);
        let off: ProactiveBotSettings = serde_json::from_str(r#"{"enabled":false}"#).unwrap();
        assert!(!off.enabled);
        assert!(!cfg.sources.slack_enabled);
        assert!(!cfg.sources.discord_enabled);
        assert!(cfg.sources.slack_channel_ids.is_empty());
        assert!(cfg.sources.discord_channel_ids.is_empty());
        assert_eq!(cfg.morning_briefing_time, "08:30");
        assert_eq!(cfg.morning_briefing_weekdays, vec![1, 2, 3, 4, 5]);
        assert_eq!(cfg.daily_token_budget, 50_000);
        assert_eq!(cfg.nudge_cooldown_minutes, 30);
        assert!(cfg.validate().is_ok());
    }

    #[test]
    fn validate_rejects_bad_time_and_non_snowflake_discord_channel() {
        let mut cfg = ProactiveBotSettings {
            morning_briefing_time: "25:99".into(),
            ..Default::default()
        };
        assert!(cfg.validate().is_err());

        cfg.morning_briefing_time = "08:30".into();
        cfg.sources.discord_channel_ids = vec!["../escape".into()];
        assert!(cfg.validate().is_err());

        cfg.sources.discord_channel_ids = vec!["123456789012345678".into()];
        assert!(cfg.validate().is_ok());
    }

    #[test]
    fn debug_redacts_discord_token_and_approval_nonce() {
        let action = ProactiveAction::UpdateDiscordToken {
            token: Some("super-secret-discord-bot-token".into()),
        };
        let dbg = format!("{action:?}");
        assert!(!dbg.contains("super-secret-discord-bot-token"));
        assert!(dbg.contains("[redacted]"));

        let send = ProactiveAction::SendDraft {
            draft_id: "drf_1".into(),
            approval_nonce: "nonce-secret-xyz".into(),
            expected_channel_id: "C123".into(),
            expected_thread_ts: None,
            text: "Looks good!".into(),
            approved_text_sha256: "abc".into(),
        };
        let send_dbg = format!("{send:?}");
        assert!(!send_dbg.contains("nonce-secret-xyz"));
        assert!(send_dbg.contains("[redacted]"));
    }
}
