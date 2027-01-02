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

use crate::usage::{
    ProviderCreditsSnapshot, ProviderResetCredits, ProviderUsageSnapshot, ProviderUsageStatus,
    ProviderUsageWindow, ThreadTokenUsageSnapshot, UsageWindowKind,
};
use serde::{Deserialize, Deserializer};
use serde_json::Value;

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
    #[serde(default, deserialize_with = "present")]
    pub credits: Option<Option<CreditsSnapshot>>,
    /// Which limit stopped the account (pinned RateLimitReachedType).
    #[serde(default, deserialize_with = "present")]
    pub rate_limit_reached_type: Option<Option<String>>,
    /// Null means unavailable, not that the spend limit is free again.
    #[serde(default, deserialize_with = "present")]
    pub spend_control_reached: Option<Option<bool>>,
}

/// Codex CreditsSnapshot (pinned schema): the account's paid credits.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreditsSnapshot {
    pub has_credits: bool,
    pub unlimited: bool,
    #[serde(default)]
    pub balance: Option<String>,
}

/// Codex RateLimitResetCreditsSummary (pinned schema): earned resets of the plan limits.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResetCreditsSummary {
    #[serde(default)]
    pub available_count: i64,
    /// Null when only the count is known.
    #[serde(default)]
    pub credits: Option<Vec<ResetCredit>>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResetCredit {
    pub id: String,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub expires_at: Option<i64>,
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
    /// Decimal amount, or `"unlimited"` when the provider has no spend cap (Codex 0.179.0).
    #[serde(default)]
    pub limit: Option<String>,
    /// Unit of `used` and any numeric `limit` (`"credit"` or `"usd"`; omitted by older servers).
    #[serde(default)]
    pub unit: Option<String>,
    pub remaining_percent: f64,
    pub resets_at: i64,
}

impl SpendControlLimit {
    /// True when the provider reports no spend cap (`limit == "unlimited"`). Codex 0.179.0 sends
    /// `remainingPercent = 100` for compatibility and instructs clients to ignore it for display
    /// and warnings.
    pub fn is_unlimited(&self) -> bool {
        self.limit
            .as_deref()
            .is_some_and(|l| l.trim().eq_ignore_ascii_case("unlimited"))
    }
}

/// account/rateLimits/read (GetAccountRateLimitsResponse), the fields GOAT reads.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RateLimitsRead {
    #[serde(default)]
    pub account_id: Option<String>,
    #[serde(default)]
    pub rate_limits: Option<RateLimitSnapshot>,
    #[serde(default)]
    pub rate_limits_by_limit_id: Option<std::collections::HashMap<String, RateLimitSnapshot>>,
    /// The backend's word on whether the plan's included usage is open now; null = not known.
    #[serde(default)]
    pub ordinary_usage_allowed: Option<bool>,
    #[serde(default)]
    pub rate_limit_reset_credits: Option<ResetCreditsSummary>,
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

/// Merge a sparse rolling `account/rateLimits/updated` snapshot onto `previous`.
///
/// Per the Codex v2 wire contract, rolling updates are sparse: omitted fields AND explicit `null`
/// fields (including `spendControlReached: null`) mean unavailable and never clear a previously
/// observed value. Model-specific limits (`limitId` other than `"codex"`) never replace the main
/// allowance.
pub fn merge(
    previous: Option<RateLimitSnapshot>,
    update: RateLimitSnapshot,
) -> Option<RateLimitSnapshot> {
    if !update.is_main() {
        return previous;
    }
    Some(merge_bucket(previous, update))
}

/// Sparse rolling merge for any single rate-limit bucket (main or per-`limitId`).
/// Never clears previously observed non-null fields when the update carries `null` or omits them.
pub fn merge_bucket(
    previous: Option<RateLimitSnapshot>,
    update: RateLimitSnapshot,
) -> RateLimitSnapshot {
    let Some(mut merged) = previous else {
        return update;
    };
    if matches!(update.limit_id, Some(Some(_))) {
        merged.limit_id = update.limit_id;
    }
    if matches!(update.plan_type, Some(Some(_))) {
        merged.plan_type = update.plan_type;
    }
    if matches!(update.primary, Some(Some(_))) {
        merged.primary = update.primary;
    }
    if matches!(update.secondary, Some(Some(_))) {
        merged.secondary = update.secondary;
    }
    if matches!(update.individual_limit, Some(Some(_))) {
        merged.individual_limit = update.individual_limit;
    }
    if matches!(update.credits, Some(Some(_))) {
        merged.credits = update.credits;
    }
    if matches!(update.rate_limit_reached_type, Some(Some(_))) {
        merged.rate_limit_reached_type = update.rate_limit_reached_type;
    }
    if matches!(update.spend_control_reached, Some(Some(_))) {
        merged.spend_control_reached = update.spend_control_reached;
    }
    merged
}

/// Select the main (`"codex"` or legacy) snapshot from a [RateLimitsRead], merging any non-null
/// metadata from legacy `rateLimits` when `rateLimitsByLimitId["codex"]` omits it.
fn select_main_from_read(read: &RateLimitsRead) -> Option<RateLimitSnapshot> {
    let by_id = read
        .rate_limits_by_limit_id
        .as_ref()
        .and_then(|map| map.get("codex"))
        .cloned();
    match (by_id, read.rate_limits.clone()) {
        (Some(codex), Some(legacy)) if legacy.is_main() => Some(merge_bucket(Some(legacy), codex)),
        (Some(codex), _) => Some(codex),
        (None, Some(legacy)) => Some(legacy),
        (None, None) => None,
    }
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
    Some(crate::time::rfc3339_ms(seconds.checked_mul(1000)?))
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
        && !limit.is_unlimited()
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

/// The account's paid credits. None can be spent once the workspace's are used up or its spend limit is
/// reached, whatever the balance says.
pub fn credits(snapshot: &RateLimitSnapshot) -> Option<ProviderCreditsSnapshot> {
    if !snapshot.is_main() {
        return None;
    }
    let credits = snapshot.credits.as_ref()?.as_ref()?;
    let reached = snapshot
        .rate_limit_reached_type
        .as_ref()
        .and_then(|t| t.as_deref());
    let depleted = matches!(
        reached,
        Some("workspace_owner_credits_depleted" | "workspace_member_credits_depleted")
    );
    // Codex names the workspace's spend limit a usage limit (GOAT 1 codexUsageLimits.ts:204).
    let spend_limit = snapshot.spend_control_reached == Some(Some(true))
        || matches!(
            reached,
            Some("workspace_owner_usage_limit_reached" | "workspace_member_usage_limit_reached")
        );
    Some(ProviderCreditsSnapshot {
        has_credits: credits.has_credits && !depleted && !spend_limit,
        unlimited: credits.unlimited,
        balance: credits
            .balance
            .as_deref()
            .map(str::trim)
            .filter(|b| !b.is_empty() && b.len() <= 64)
            .map(str::to_owned),
    })
}

/// Earned resets, with the one that expires first (one without an expiry comes last).
pub fn reset_credits(summary: &ResetCreditsSummary) -> Option<ProviderResetCredits> {
    let available_count = u32::try_from(summary.available_count)
        .ok()
        .filter(|n| *n > 0)?;
    let next = summary
        .credits
        .iter()
        .flatten()
        .filter(|c| c.status.as_deref().is_none_or(|s| s == "available"))
        .min_by_key(|c| c.expires_at.unwrap_or(i64::MAX));
    Some(ProviderResetCredits {
        available_count,
        next_expires_at: next.and_then(|c| iso_from_epoch_seconds(c.expires_at)),
        next_credit_id: next.map(|c| c.id.clone()),
    })
}

/// Puts the backend's word on the plan's included usage over what the percentages suggest: allowed means no
/// plan window is used up, refused means the fullest one is.
fn apply_ordinary_usage(windows: &mut [ProviderUsageWindow], allowed: Option<bool>) {
    let plan = |w: &&mut ProviderUsageWindow| w.id != "individual";
    match allowed {
        Some(true) => windows
            .iter_mut()
            .filter(plan)
            .filter(|w| w.used_percent >= 100.0)
            .for_each(|w| w.exhausted = Some(false)),
        Some(false) => {
            if let Some(fullest) = windows
                .iter_mut()
                .filter(plan)
                .max_by(|a, b| a.used_percent.total_cmp(&b.used_percent))
            {
                fullest.exhausted = Some(true);
            }
        }
        None => {}
    }
}

/// Whether `read` carries a main (`"codex"` or empty/absent `limitId`) rate-limit snapshot.
///
/// Mirrors [snapshot_from_read]'s selection: if `rateLimitsByLimitId` contains `"codex"`, that
/// entry is checked; otherwise `rateLimits` is checked. A response with only model-specific
/// limits returns `false` so callers preserve any earlier main allowance.
pub fn read_has_main_limit(read: &RateLimitsRead) -> bool {
    let selected = read
        .rate_limits_by_limit_id
        .as_ref()
        .and_then(|by_id| by_id.get("codex"))
        .or(read.rate_limits.as_ref());
    selected.is_some_and(RateLimitSnapshot::is_main)
}

/// Build a [ProviderUsageSnapshot] directly from a one-shot `account/rateLimits/read` answer.
pub fn snapshot_from_read<I: Clone>(
    instance: &I,
    read: RateLimitsRead,
    now_ms: i64,
) -> ProviderUsageSnapshot<I> {
    let snapshot = select_main_from_read(&read);
    let main = snapshot.and_then(|snap| merge(None, snap));
    let mut windows = main.as_ref().map(windows).unwrap_or_default();
    apply_ordinary_usage(&mut windows, read.ordinary_usage_allowed);
    ProviderUsageSnapshot {
        provider_instance_id: instance.clone(),
        account_id: read.account_id,
        checked_at: crate::time::rfc3339_ms(now_ms),
        windows,
        status: None,
        status_detail: None,
        credits: main.as_ref().and_then(credits).map(Box::new),
        reset_credits: read
            .rate_limit_reset_credits
            .as_ref()
            .and_then(reset_credits)
            .map(Box::new),
    }
}

/// Build an unavailable [ProviderUsageSnapshot] when a probe's rate-limits read fails or times out.
pub fn unavailable_snapshot<I: Clone>(
    instance: &I,
    checked_at: String,
    status_detail: Option<String>,
) -> ProviderUsageSnapshot<I> {
    ProviderUsageSnapshot {
        provider_instance_id: instance.clone(),
        account_id: None,
        checked_at,
        windows: Vec::new(),
        status: Some(ProviderUsageStatus::Unavailable),
        status_detail,
        credits: None,
        reset_credits: None,
    }
}

/// What went to the host last.
#[derive(Debug, Clone, PartialEq)]
struct Handed {
    windows: Vec<ProviderUsageWindow>,
    credits: Option<ProviderCreditsSnapshot>,
    reset_credits: Option<ProviderResetCredits>,
}

/// One session's view of its account's rate limits.
#[derive(Debug, Default)]
pub struct AccountUsage {
    merged: Option<RateLimitSnapshot>,
    /// Multi-bucket view keyed by `limitId` (from `rateLimitsByLimitId` and rolling updates).
    by_limit_id: std::collections::HashMap<String, RateLimitSnapshot>,
    account_id: Option<String>,
    /// Bumped by every notification: a read answered after one is older than it.
    generation: u64,
    /// Authoritative `ordinaryUsageAllowed` from `account/rateLimits/read`.
    /// `None` means unavailable; never inferred from percentages or reset times.
    ordinary_usage_allowed: Option<bool>,
    reset_credits: Option<ProviderResetCredits>,
    sent: Option<Handed>,
    /// When [Self::sent] went out (ms since the epoch).
    sent_at_ms: Option<i64>,
}

impl AccountUsage {
    /// The generation to hand back with a read's answer.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Strict backend `ordinaryUsageAllowed` (`None` = unavailable; never inferred).
    pub fn ordinary_usage_allowed(&self) -> Option<bool> {
        self.ordinary_usage_allowed
    }

    /// Whether the backend explicitly confirmed ordinary included usage is allowed.
    /// Never inferred from percentages or elapsed reset times.
    pub fn is_ordinary_usage_allowed(&self) -> bool {
        self.ordinary_usage_allowed == Some(true)
    }

    /// Read a per-`limitId` bucket observed via `rateLimitsByLimitId` or rolling updates.
    pub fn bucket(&self, limit_id: &str) -> Option<&RateLimitSnapshot> {
        self.by_limit_id.get(limit_id)
    }

    /// All per-`limitId` buckets observed so far.
    pub fn buckets(&self) -> &std::collections::HashMap<String, RateLimitSnapshot> {
        &self.by_limit_id
    }

    /// Drop any buffered sign-in limits (used when a session resolves to a non-OpenAI route so
    /// pre-route ChatGPT backend readings cannot leak into the routed endpoint's limits).
    pub fn clear(&mut self) {
        self.generation += 1;
        self.merged = None;
        self.by_limit_id.clear();
        self.account_id = None;
        self.ordinary_usage_allowed = None;
        self.reset_credits = None;
        self.sent = None;
        self.sent_at_ms = None;
    }

    /// account/rateLimits/updated (sparse rolling update).
    ///
    /// Never clears previously observed fields on `null`, and never infers recovery of a
    /// previously denied `ordinaryUsageAllowed == Some(false)` from rolling percentages or resets.
    pub fn on_update(&mut self, update: RateLimitSnapshot) {
        self.generation += 1;
        // A rolling update never carries `ordinaryUsageAllowed`. If the backend previously said
        // `Some(true)`, clear it to `None` (unavailable) so a newly exhausted window is not masked;
        // if the backend previously said `Some(false)`, preserve `Some(false)` until an explicit
        // `account/rateLimits/read` confirms `Some(true)`.
        if self.ordinary_usage_allowed == Some(true) {
            self.ordinary_usage_allowed = None;
        }
        if let Some(limit_id) = update
            .limit()
            .filter(|id| !id.is_empty())
            .map(str::to_owned)
        {
            let prev = self.by_limit_id.remove(&limit_id);
            self.by_limit_id
                .insert(limit_id, merge_bucket(prev, update.clone()));
        }
        self.merged = merge(self.merged.take(), update);
    }

    /// Apply multi-bucket rolling updates when `rateLimitsByLimitId` accompanies an update.
    pub fn on_update_buckets(
        &mut self,
        by_limit_id: std::collections::HashMap<String, RateLimitSnapshot>,
    ) {
        for (limit_id, snapshot) in by_limit_id {
            let prev = self.by_limit_id.remove(&limit_id);
            let merged = merge_bucket(prev, snapshot);
            if limit_id == "codex" {
                self.merged = merge(self.merged.take(), merged.clone());
            }
            self.by_limit_id.insert(limit_id, merged);
        }
    }

    /// account/rateLimits/updated from a custom/routed endpoint (never attaches the local
    /// ChatGPT sign-in's account_id).
    pub fn on_update_routed(&mut self, update: RateLimitSnapshot) {
        self.account_id = None;
        self.on_update(update);
    }

    /// The answer to a read sent at `generation`; a notification that landed meanwhile wins
    /// (v1 readUsageLimitReset).
    pub fn on_read(&mut self, generation: u64, read: RateLimitsRead) {
        if read.account_id.is_some() {
            self.account_id = read.account_id.clone();
        }
        self.reset_credits = read
            .rate_limit_reset_credits
            .as_ref()
            .and_then(reset_credits);
        if generation != self.generation {
            return;
        }
        // Honor `ordinaryUsageAllowed` strictly: `None` means unavailable and never infers recovery
        // from percentages or reset times. Only explicit `Some(true)` clears a prior `Some(false)`.
        match read.ordinary_usage_allowed {
            Some(allowed) => self.ordinary_usage_allowed = Some(allowed),
            None => {
                if self.ordinary_usage_allowed != Some(false) {
                    self.ordinary_usage_allowed = None;
                }
            }
        }
        if let Some(buckets) = &read.rate_limits_by_limit_id {
            for (limit_id, snapshot) in buckets {
                self.by_limit_id.insert(limit_id.clone(), snapshot.clone());
            }
        }
        let Some(snapshot) = select_main_from_read(&read) else {
            return;
        };
        // Authoritative read replaces main snapshot fields so cleared caps/flags recover cleanly,
        // whereas sparse `account/rateLimits/updated` notifications never clear prior state.
        self.merged = Some(snapshot);
    }

    /// The snapshot to hand the host after an observation at `now_ms`: at once when its windows
    /// changed since the last one handed over, and the same windows again once [REVERIFY_MS] has
    /// passed (a new checkedAt: verified again).
    pub fn changed<I: Clone>(
        &mut self,
        instance: &I,
        now_ms: i64,
    ) -> Option<ProviderUsageSnapshot<I>> {
        let mut windows = self.merged.as_ref().map(windows).unwrap_or_default();
        apply_ordinary_usage(&mut windows, self.ordinary_usage_allowed);
        let next = Handed {
            windows,
            credits: self.merged.as_ref().and_then(credits),
            reset_credits: self.reset_credits.clone(),
        };
        // Nothing known yet stays quiet; a known allowance whose last window was cleared goes
        // out empty, so the host drops it instead of showing a stale one.
        if next.windows.is_empty() && self.sent.is_none() {
            return None;
        }
        let recent = self
            .sent_at_ms
            .is_some_and(|at| now_ms.saturating_sub(at) < REVERIFY_MS);
        if self.sent.as_ref() == Some(&next) && recent {
            return None;
        }
        self.sent = Some(next.clone());
        self.sent_at_ms = Some(now_ms);
        let checked_at = crate::time::rfc3339_ms(now_ms);
        Some(ProviderUsageSnapshot {
            provider_instance_id: instance.clone(),
            account_id: self.account_id.clone(),
            checked_at,
            windows: next.windows,
            status: None,
            status_detail: None,
            credits: next.credits.map(Box::new),
            reset_credits: next.reset_credits.map(Box::new),
        })
    }

    /// When every exhausted window has reset (GOAT 1 codexUsageLimitResetAt,
    /// codexUsageLimits.ts:231-244): the latest `resets_at` among them, if it is after `now_ms`.
    /// An exhausted window without a reset makes the whole reset unknown, so a resume never
    /// fires at one window's reset while another is still spent.
    pub fn usage_limit_reset_at(&self, now_ms: i64) -> Option<String> {
        let mut windows = self.merged.as_ref().map(windows)?;
        apply_ordinary_usage(&mut windows, self.ordinary_usage_allowed);
        let mut latest: Option<(i64, String)> = None;
        for w in windows
            .into_iter()
            .filter(|w| w.exhausted.unwrap_or(w.used_percent >= 100.0))
        {
            let at = w.resets_at?;
            let ms = crate::time::parse_rfc3339_ms(&at)?;
            if latest.as_ref().is_none_or(|(best, _)| ms > *best) {
                latest = Some((ms, at));
            }
        }
        latest.filter(|(ms, _)| *ms > now_ms).map(|(_, at)| at)
    }
}

#[cfg(test)]
mod reset_tests {
    use super::*;

    fn window(used_percent: f64, resets_at: Option<i64>) -> Option<Option<RateLimitWindow>> {
        Some(Some(
            serde_json::from_value(serde_json::json!({
                "usedPercent": used_percent,
                "resetsAt": resets_at,
            }))
            .unwrap(),
        ))
    }

    fn usage(
        primary: Option<Option<RateLimitWindow>>,
        secondary: Option<Option<RateLimitWindow>>,
    ) -> AccountUsage {
        let mut snapshot: RateLimitSnapshot =
            serde_json::from_value(serde_json::json!({})).unwrap();
        snapshot.primary = primary;
        snapshot.secondary = secondary;
        let mut usage = AccountUsage::default();
        usage.on_update(snapshot);
        usage
    }

    /// GOAT 1 codexUsageLimitResetAt: every exhausted window must reset first, and an exhausted
    /// window without a reset leaves the reset unknown.
    #[test]
    fn the_reset_waits_for_every_exhausted_window_and_is_unknown_when_one_has_none() {
        let now = 1_900_000_000_000;
        let both = usage(
            window(100.0, Some(1_900_003_600)),
            window(100.0, Some(1_900_090_000)),
        );
        assert_eq!(
            both.usage_limit_reset_at(now),
            Some(crate::time::rfc3339_ms(1_900_090_000_000))
        );
        let one_spent = usage(
            window(100.0, Some(1_900_003_600)),
            window(40.0, Some(1_900_090_000)),
        );
        assert_eq!(
            one_spent.usage_limit_reset_at(now),
            Some(crate::time::rfc3339_ms(1_900_003_600_000))
        );
        let unknown = usage(window(100.0, Some(1_900_003_600)), window(100.0, None));
        assert_eq!(unknown.usage_limit_reset_at(now), None);
        let past = usage(window(100.0, Some(1_800_000_000)), None);
        assert_eq!(past.usage_limit_reset_at(now), None);
    }
}

#[cfg(test)]
#[path = "usage_credits_tests.rs"]
mod credits_tests;

#[derive(Debug, Default)]
struct TokenBreakdown {
    total_tokens: Option<u64>,
    input_tokens: Option<u64>,
    cached_input_tokens: Option<u64>,
    output_tokens: Option<u64>,
    reasoning_output_tokens: Option<u64>,
}

fn safe_token_count(value: Option<&Value>) -> Option<u64> {
    let value = value?;
    if let Some(n) = value.as_u64() {
        return (n <= MAX_SAFE_INTEGER).then_some(n);
    }
    if let Some(n) = value.as_i64() {
        return u64::try_from(n).ok().filter(|v| *v <= MAX_SAFE_INTEGER);
    }
    let f = value.as_f64()?;
    if !f.is_finite() || f < 0.0 {
        return None;
    }
    let n = f.round() as u64;
    (n <= MAX_SAFE_INTEGER).then_some(n)
}

fn parse_breakdown(value: Option<&Value>) -> Option<TokenBreakdown> {
    let obj = value?.as_object()?;
    let input_tokens = safe_token_count(obj.get("inputTokens"));
    let cached_input_tokens = safe_token_count(obj.get("cachedInputTokens"));
    let output_tokens = safe_token_count(obj.get("outputTokens"));
    let reasoning_output_tokens = safe_token_count(obj.get("reasoningOutputTokens"));
    let total_tokens = safe_token_count(obj.get("totalTokens")).or_else(|| {
        if input_tokens.is_some() || output_tokens.is_some() {
            let sum = input_tokens
                .unwrap_or(0)
                .saturating_add(output_tokens.unwrap_or(0));
            (sum <= MAX_SAFE_INTEGER).then_some(sum)
        } else {
            None
        }
    });
    if total_tokens.is_none()
        && input_tokens.is_none()
        && cached_input_tokens.is_none()
        && output_tokens.is_none()
        && reasoning_output_tokens.is_none()
    {
        return None;
    }
    Some(TokenBreakdown {
        total_tokens,
        input_tokens,
        cached_input_tokens,
        output_tokens,
        reasoning_output_tokens,
    })
}

/// Parse Codex `thread/tokenUsage/updated` `tokenUsage` payload into a [ThreadTokenUsageSnapshot].
///
/// `used_tokens` tracks the latest request's context fill (`last.totalTokens`, falling back to
/// `total.totalTokens`), while `total_processed_tokens` and the top-level token breakdowns record
/// the cumulative thread totals (`total.*`) and `last_*` record the latest turn breakdown.
pub fn parse_token_usage(value: &Value) -> Option<ThreadTokenUsageSnapshot> {
    let obj = value.as_object()?;
    let last = parse_breakdown(obj.get("last"));
    let total = parse_breakdown(obj.get("total"));
    if last.is_none() && total.is_none() {
        return None;
    }
    let max_tokens = safe_token_count(obj.get("modelContextWindow")).filter(|w| *w > 0);
    let last_used = last.as_ref().and_then(|b| b.total_tokens);
    let total_used = total.as_ref().and_then(|b| b.total_tokens);
    let used_tokens = last_used.filter(|v| *v > 0).or(total_used).or(last_used)?;
    Some(ThreadTokenUsageSnapshot {
        used_tokens,
        total_processed_tokens: total_used,
        max_tokens,
        input_tokens: total
            .as_ref()
            .and_then(|b| b.input_tokens)
            .or_else(|| last.as_ref().and_then(|b| b.input_tokens)),
        cached_input_tokens: total
            .as_ref()
            .and_then(|b| b.cached_input_tokens)
            .or_else(|| last.as_ref().and_then(|b| b.cached_input_tokens)),
        output_tokens: total
            .as_ref()
            .and_then(|b| b.output_tokens)
            .or_else(|| last.as_ref().and_then(|b| b.output_tokens)),
        reasoning_output_tokens: total
            .as_ref()
            .and_then(|b| b.reasoning_output_tokens)
            .or_else(|| last.as_ref().and_then(|b| b.reasoning_output_tokens)),
        last_used_tokens: last_used,
        last_input_tokens: last.as_ref().and_then(|b| b.input_tokens),
        last_cached_input_tokens: last.as_ref().and_then(|b| b.cached_input_tokens),
        last_output_tokens: last.as_ref().and_then(|b| b.output_tokens),
        last_reasoning_output_tokens: last.as_ref().and_then(|b| b.reasoning_output_tokens),
        tool_uses: None,
        duration_ms: None,
        auto_compact_threshold: None,
        cache_miss_cause: None,
        compacts_automatically: None,
        cost: None,
    })
}

#[cfg(test)]
mod rate_limit_sync_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn rate_limits_by_limit_id_sparse_nulls_and_strict_ordinary_usage_allowed() {
        let read: RateLimitsRead = serde_json::from_value(json!({
            "accountId": "acct-1",
            "ordinaryUsageAllowed": false,
            "rateLimits": {
                "limitId": "codex",
                "planType": "pro",
                "primary": {"usedPercent": 92.0, "resetsAt": 1_900_003_600},
                "credits": {"hasCredits": true, "unlimited": false, "balance": "10.00"},
                "spendControlReached": true
            },
            "rateLimitsByLimitId": {
                "codex": {"limitId": "codex", "primary": {"usedPercent": 95.0, "resetsAt": 1_900_003_600}},
                "gpt-6.3-astra": {"limitId": "gpt-6.3-astra", "primary": {"usedPercent": 40.0, "resetsAt": 1_900_007_200}}
            }
        }))
        .unwrap();

        let mut usage = AccountUsage::default();
        let gen1 = usage.generation();
        usage.on_read(gen1, read);
        assert_eq!(usage.ordinary_usage_allowed(), Some(false));
        assert!(!usage.is_ordinary_usage_allowed());
        assert!(usage.bucket("gpt-6.3-astra").is_some());
        let snap = usage
            .changed(&"codex".to_owned(), 1_900_000_000_000)
            .unwrap();
        assert_eq!(snap.windows[0].used_percent, 95.0);
        assert_eq!(snap.windows[0].exhausted, Some(true));
        assert_eq!(snap.credits.as_ref().map(|c| c.has_credits), Some(false));

        let sparse: RateLimitSnapshot = serde_json::from_value(json!({
            "limitId": "codex",
            "primary": {"usedPercent": 10.0, "resetsAt": 1_800_000_000},
            "planType": null,
            "credits": null,
            "spendControlReached": null,
            "rateLimitReachedType": null
        }))
        .unwrap();
        usage.on_update(sparse);
        assert_eq!(usage.ordinary_usage_allowed(), Some(false));
        let after_sparse = usage
            .changed(&"codex".to_owned(), 1_900_000_001_000)
            .unwrap();
        assert_eq!(after_sparse.windows[0].exhausted, Some(true));
        assert!(!after_sparse.credits.unwrap().spendable());

        let gen2 = usage.generation();
        usage.on_read(
            gen2,
            serde_json::from_value(json!({
                "ordinaryUsageAllowed": null,
                "rateLimits": {"limitId": "codex", "primary": {"usedPercent": 0.0}}
            }))
            .unwrap(),
        );
        assert_eq!(usage.ordinary_usage_allowed(), Some(false));

        let gen3 = usage.generation();
        usage.on_read(
            gen3,
            serde_json::from_value(json!({
                "ordinaryUsageAllowed": true,
                "rateLimits": {"limitId": "codex", "primary": {"usedPercent": 100.0}}
            }))
            .unwrap(),
        );
        assert_eq!(usage.ordinary_usage_allowed(), Some(true));
        assert!(usage.is_ordinary_usage_allowed());
    }
}
