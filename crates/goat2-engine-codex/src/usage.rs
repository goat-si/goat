//! Codex account rate limits as the host's usage snapshot (PRD part3/agents, composer usage ring).
//!
//! v1 apps/server/src/provider/codexUsageLimits.ts @916b5ccc1b2: Codex's account/rateLimits/updated
//! notifications are sparse (an omitted field keeps the earlier value, null clears it) and model
//! specific limits (limitId other than "codex") never replace the main allowance
//! (mergeCodexRateLimits); primary and secondary are positions whose length is windowDurationMins
//! or, when absent, 5 hours / one week (a month for the Free and Go plans), and the account's
//! spend-control limit is a monthly window (codexRateLimitsToWindows); windows sort session,
//! weekly, monthly, then id (provider-core usageLimits.ts sortWindows). The driver keeps the
//! merged state and hands the host the whole snapshot whenever its windows change.
//!
//! GOAT 2 (lane E2's usage freshness, 2026-11-30): a session reads the account's limits once when
//! it opens (account/rateLimits/read), so the ring has a value before the first turn after a host
//! restart, and an unchanged observation goes out again at most every [REVERIFY_MS], so the
//! snapshot's checkedAt says when the windows were last verified.

use goat2_contracts::{
    ProviderInstanceId, ProviderUsageSnapshot, ProviderUsageStatus, ProviderUsageWindow,
    UsageWindowKind,
};
use serde::{Deserialize, Deserializer};

const SESSION_MINS: i64 = 5 * 60;
const WEEK_MINS: i64 = 7 * 24 * 60;
/// Largest integer the providers wire carries exactly (JavaScript's Number.MAX_SAFE_INTEGER).
const MAX_SAFE_INTEGER: u64 = (1 << 53) - 1;
const MONTH_MINS: i64 = 30 * 24 * 60;
/// An unchanged snapshot goes out again at most this often (lane E2 and lane E: 60 s).
pub const REVERIFY_MS: i64 = 60_000;

/// Present (possibly null) versus omitted: `None` = omitted, `Some(None)` = null.
fn present<'de, D, T>(d: D) -> Result<Option<Option<T>>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(d).map(Some)
}

/// Codex RateLimitSnapshot (pinned schema), the fields the windows come from.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RateLimitSnapshot {
    #[serde(default, deserialize_with = "present")]
    pub limit_id: Option<Option<String>>,
    #[serde(default, deserialize_with = "present")]
    pub plan_type: Option<Option<String>>,
    #[serde(default, deserialize_with = "present")]
    pub primary: Option<Option<RateLimitWindow>>,
    #[serde(default, deserialize_with = "present")]
    pub secondary: Option<Option<RateLimitWindow>>,
    #[serde(default, deserialize_with = "present")]
    pub individual_limit: Option<Option<SpendControlLimit>>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RateLimitWindow {
    pub used_percent: f64,
    #[serde(default)]
    pub resets_at: Option<i64>,
    #[serde(default)]
    pub window_duration_mins: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpendControlLimit {
    pub remaining_percent: f64,
    pub resets_at: i64,
}

/// account/rateLimits/read (GetAccountRateLimitsResponse), the fields GOAT reads.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RateLimitsRead {
    #[serde(default)]
    pub account_id: Option<String>,
    pub rate_limits: RateLimitSnapshot,
    #[serde(default)]
    pub rate_limits_by_limit_id: Option<std::collections::HashMap<String, RateLimitSnapshot>>,
}

impl RateLimitSnapshot {
    fn limit(&self) -> Option<&str> {
        self.limit_id.as_ref().and_then(|l| l.as_deref())
    }

    fn is_main(&self) -> bool {
        // v1 tests `limitId && limitId !== "codex"`: an empty id is the main allowance too.
        self.limit().is_none_or(|l| l.is_empty() || l == "codex")
    }
}

/// v1 mergeCodexRateLimits.
pub fn merge(
    previous: Option<RateLimitSnapshot>,
    update: RateLimitSnapshot,
) -> Option<RateLimitSnapshot> {
    if !update.is_main() {
        return previous;
    }
    let Some(mut merged) = previous else {
        return Some(update);
    };
    if update.limit_id.is_some() {
        merged.limit_id = update.limit_id;
    }
    if update.plan_type.is_some() {
        merged.plan_type = update.plan_type;
    }
    if update.primary.is_some() {
        merged.primary = update.primary;
    }
    if update.secondary.is_some() {
        merged.secondary = update.secondary;
    }
    if update.individual_limit.is_some() {
        merged.individual_limit = update.individual_limit;
    }
    Some(merged)
}

fn clamp_percent(value: f64) -> f64 {
    if value.is_finite() {
        value.clamp(0.0, 100.0)
    } else {
        0.0
    }
}

fn iso_from_epoch_seconds(value: Option<i64>) -> Option<String> {
    let seconds = value.filter(|s| *s > 0)?;
    Some(crate::items::rfc3339_ms(seconds.checked_mul(1000)?))
}

fn kind_for(mins: i64) -> UsageWindowKind {
    if mins >= MONTH_MINS {
        UsageWindowKind::Monthly
    } else if mins >= WEEK_MINS {
        UsageWindowKind::Weekly
    } else {
        UsageWindowKind::Session
    }
}

fn label_for(kind: &UsageWindowKind) -> &'static str {
    match kind {
        UsageWindowKind::Session => "Session",
        UsageWindowKind::Weekly => "Weekly",
        _ => "Monthly",
    }
}

fn order(kind: &UsageWindowKind) -> u8 {
    match kind {
        UsageWindowKind::Session => 0,
        UsageWindowKind::Weekly => 1,
        UsageWindowKind::Monthly => 2,
        _ => 3,
    }
}

/// v1 codexRateLimitsToWindows, sorted as v1 makeUsageLimits sorts them.
pub fn windows(snapshot: &RateLimitSnapshot) -> Vec<ProviderUsageWindow> {
    if !snapshot.is_main() {
        return Vec::new();
    }
    let plan = snapshot.plan_type.as_ref().and_then(|p| p.as_deref());
    let monthly_plan = matches!(plan, Some("free" | "go"));
    let positions = [
        (
            "primary",
            &snapshot.primary,
            if monthly_plan {
                MONTH_MINS
            } else {
                SESSION_MINS
            },
        ),
        ("secondary", &snapshot.secondary, WEEK_MINS),
    ];
    let mut out = Vec::new();
    for (id, window, fallback) in positions {
        let Some(Some(window)) = window else { continue };
        if !window.used_percent.is_finite() {
            continue;
        }
        let mins = window.window_duration_mins.unwrap_or(fallback);
        let kind = kind_for(mins);
        out.push(ProviderUsageWindow {
            id: id.to_string(),
            label: label_for(&kind).to_string(),
            kind,
            model_ids: None,
            used_percent: clamp_percent(window.used_percent),
            resets_at: iso_from_epoch_seconds(window.resets_at),
            // The wire's safe integer range (goat2-contracts safe_u64); larger is no length.
            window_duration_mins: u64::try_from(mins).ok().filter(|m| *m <= MAX_SAFE_INTEGER),
            exhausted: None,
            observed_at: None,
        });
    }
    if let Some(Some(limit)) = &snapshot.individual_limit
        && limit.remaining_percent.is_finite()
    {
        out.push(ProviderUsageWindow {
            id: "individual".into(),
            kind: UsageWindowKind::Monthly,
            label: "Monthly credit limit".into(),
            model_ids: None,
            used_percent: clamp_percent(100.0 - limit.remaining_percent),
            resets_at: iso_from_epoch_seconds(Some(limit.resets_at)),
            window_duration_mins: None,
            // v1: a spent credit limit does not exhaust an account whose plan windows remain.
            exhausted: (!out.is_empty() && limit.remaining_percent <= 0.0).then_some(false),
            observed_at: None,
        });
    }
    out.sort_by(|a, b| {
        order(&a.kind)
            .cmp(&order(&b.kind))
            .then_with(|| a.id.cmp(&b.id))
    });
    out
}

/// One session's view of its account's rate limits.
#[derive(Debug, Default)]
pub struct AccountUsage {
    merged: Option<RateLimitSnapshot>,
    account_id: Option<String>,
    /// Bumped by every notification: a read answered after one is older than it.
    generation: u64,
    /// What went out last, and when (ms since the epoch).
    sent: Option<Sent>,
}

#[derive(Debug, PartialEq)]
struct Sent {
    windows: Vec<ProviderUsageWindow>,
    account_id: Option<String>,
    status: Option<ProviderUsageStatus>,
    at_ms: i64,
}

impl AccountUsage {
    /// The generation to hand back with a read's answer.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// account/rateLimits/updated. Whether it observed the main allowance: a model-specific
    /// limit changes nothing and verifies nothing (pen-cc-03 round 2 on ff5760d).
    pub fn on_update(&mut self, update: RateLimitSnapshot) -> bool {
        self.generation += 1;
        if !update.is_main() {
            return false;
        }
        self.merged = merge(self.merged.take(), update);
        true
    }

    /// The answer to a read sent at `generation` (v1 readUsageLimitReset). Notifications that
    /// landed meanwhile win; the read still fills what none of them set, so a sparse
    /// notification does not hide the read's other windows (pen-cc-03 round 2). A notification
    /// Codex sent before its answer but that is handled after it is not told apart: the transport
    /// hands answers and notifications over on separate channels.
    pub fn on_read(&mut self, generation: u64, read: RateLimitsRead) {
        if read.account_id.is_some() {
            self.account_id = read.account_id;
        }
        let snapshot = read
            .rate_limits_by_limit_id
            .and_then(|mut by_id| by_id.remove("codex"))
            .unwrap_or(read.rate_limits);
        self.merged = if generation == self.generation {
            merge(self.merged.take(), snapshot)
        } else {
            match self.merged.take() {
                Some(newer) => merge(Some(snapshot), newer),
                None => merge(None, snapshot),
            }
        };
    }

    /// The snapshot to hand the host after a successful observation at `now_ms`: at once when
    /// its windows, account or status changed since the last one handed over, and the same again
    /// once [REVERIFY_MS] has passed (a new checkedAt: verified again).
    pub fn changed(
        &mut self,
        instance: &ProviderInstanceId,
        now_ms: i64,
    ) -> Option<ProviderUsageSnapshot> {
        // Nothing known yet stays quiet, an account without limits included: an older session's
        // value is the host's to mark stale when that session ends (E2, C5-17). A known allowance
        // whose last window was cleared goes out empty, so the host drops it.
        if self.sent.is_none() && self.merged.as_ref().is_none_or(|m| windows(m).is_empty()) {
            return None;
        }
        self.hand_over(instance, now_ms, None)
    }

    /// The session's read failed or timed out: the host learns that with the windows this
    /// session really holds, or none (lane C C5-17 ProviderUsageStatus::Unavailable).
    pub fn unavailable(
        &mut self,
        instance: &ProviderInstanceId,
        now_ms: i64,
    ) -> Option<ProviderUsageSnapshot> {
        self.hand_over(instance, now_ms, Some(ProviderUsageStatus::Unavailable))
    }

    fn hand_over(
        &mut self,
        instance: &ProviderInstanceId,
        now_ms: i64,
        status: Option<ProviderUsageStatus>,
    ) -> Option<ProviderUsageSnapshot> {
        let windows = self.merged.as_ref().map(windows).unwrap_or_default();
        if let Some(sent) = &self.sent
            && sent.windows == windows
            && sent.account_id == self.account_id
            && sent.status == status
            && now_ms.saturating_sub(sent.at_ms) < REVERIFY_MS
        {
            return None;
        }
        self.sent = Some(Sent {
            windows: windows.clone(),
            account_id: self.account_id.clone(),
            status: status.clone(),
            at_ms: now_ms,
        });
        Some(ProviderUsageSnapshot {
            provider_instance_id: instance.clone(),
            account_id: self.account_id.clone(),
            checked_at: crate::items::rfc3339_ms(now_ms),
            windows,
            status,
        })
    }
}
