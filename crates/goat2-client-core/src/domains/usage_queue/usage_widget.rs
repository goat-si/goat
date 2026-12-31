//! Home-screen subscription usage widget projection & deep-link sanitizer (`MIG-15`).
//!
//! Mirrors Android `SubscriptionUsageWidgetModel.kt`.

use std::collections::{HashMap, HashSet};

use super::time::{ZoneOffsets, format_widget_timestamp_utc, format_widget_timestamp_with_offset};
use super::usage_types::{
    UsageEnvironmentSummary, UsageLimitAccount, UsageLimitWindow, UsageLimitWindowKind,
    UsageProviderKind, WidgetAccount, WidgetProviderState, WidgetSnapshot, WidgetWindow,
};

pub const SNAPSHOT_MAX_AGE_MS: i64 = 15 * 60_000;
pub const LOW_REMAINING_THRESHOLD: i32 = 10;
pub const DEFAULT_MAX_WINDOWS_PER_PROVIDER: i32 = 6;

const ALLOWED_WIDGET_SCHEMES: [&str; 6] = [
    "goat2",
    "goat2-dev",
    "goat2-preview",
    "goat2-native",
    "goat2-native-dev",
    "goat2-native-preview",
];

pub fn sanitize_widget_deep_link(url: &str) -> String {
    if url.is_empty() || url.trim() != url || url.contains('#') {
        return String::new();
    }
    if url
        .chars()
        .any(|c| (c as u32) <= 0x1F || (c as u32) == 0x7F || c.is_whitespace())
    {
        return String::new();
    }
    let Some((scheme, after_scheme)) = url.split_once("://") else {
        return String::new();
    };
    let lower_scheme = scheme.to_ascii_lowercase();
    if !ALLOWED_WIDGET_SCHEMES.contains(&lower_scheme.as_str()) {
        return String::new();
    }
    let (route_part, query_part) = match after_scheme.split_once('?') {
        Some((r, q)) => (r, q),
        None => (after_scheme, ""),
    };
    if route_part.contains('@') || route_part.contains('\\') || route_part.contains(':') {
        return String::new();
    }
    if has_path_traversal(route_part) {
        return String::new();
    }
    if route_part.trim_start_matches('/') != "settings/usage" {
        return String::new();
    }
    if !query_part.is_empty() && query_part != "tab=limits" {
        return String::new();
    }
    url.to_owned()
}

fn has_path_traversal(route: &str) -> bool {
    route.split('/').any(|seg| {
        let lower = seg.to_ascii_lowercase();
        matches!(lower.as_str(), ".." | "%2e%2e" | "%2e." | ".%2e")
    })
}

pub(crate) fn is_valid_hex_color(raw: &str) -> bool {
    let bytes = raw.as_bytes();
    matches!(bytes.len(), 7 | 9)
        && bytes.first() == Some(&b'#')
        && bytes[1..].iter().all(u8::is_ascii_hexdigit)
}

/// Projects the home-screen widget snapshot matching Android `buildWidgetSnapshot` (UTC fallback).
pub fn project_widget_summary(
    environments: &[UsageEnvironmentSummary],
    now_epoch_ms: i64,
    deep_link_url: &str,
    max_windows_per_provider: i32,
    include_account_breakdown: bool,
) -> WidgetSnapshot {
    project_widget_summary_with_offset(
        environments,
        now_epoch_ms,
        deep_link_url,
        max_windows_per_provider,
        include_account_breakdown,
        None,
    )
}

/// Which clock the widget's reset dates are written in.
#[derive(Debug, Clone, Copy)]
pub enum WidgetClock<'a> {
    /// UTC, labelled as such.
    Utc,
    /// One offset for every date. Off by the shift for a reset past a daylight saving change.
    FixedOffsetMinutes(i32),
    /// The zone's offset on each date.
    Zone(&'a ZoneOffsets),
}

impl WidgetClock<'_> {
    fn format(self, epoch_ms: i64) -> String {
        match self {
            Self::Utc => format!("{} UTC", format_widget_timestamp_utc(epoch_ms)),
            Self::FixedOffsetMinutes(offset) => {
                format_widget_timestamp_with_offset(epoch_ms, offset)
            }
            Self::Zone(zone) => zone.format_widget_timestamp(epoch_ms),
        }
    }
}

/// Projects the home-screen widget snapshot with optional caller timezone offset in minutes
/// (plus raw `resets_at_epoch_ms` & `is_upcoming_reset` for DST-exact native localization).
pub fn project_widget_summary_with_offset(
    environments: &[UsageEnvironmentSummary],
    now_epoch_ms: i64,
    deep_link_url: &str,
    max_windows_per_provider: i32,
    include_account_breakdown: bool,
    tz_offset_minutes: Option<i32>,
) -> WidgetSnapshot {
    project_widget_summary_with_clock(
        environments,
        now_epoch_ms,
        deep_link_url,
        max_windows_per_provider,
        include_account_breakdown,
        tz_offset_minutes.map_or(WidgetClock::Utc, WidgetClock::FixedOffsetMinutes),
    )
}

/// Projects the home-screen widget snapshot with every reset date written in `clock`.
pub fn project_widget_summary_with_clock(
    environments: &[UsageEnvironmentSummary],
    now_epoch_ms: i64,
    deep_link_url: &str,
    max_windows_per_provider: i32,
    include_account_breakdown: bool,
    clock: WidgetClock<'_>,
) -> WidgetSnapshot {
    let sanitized_url = sanitize_widget_deep_link(deep_link_url);
    if environments.is_empty() {
        return WidgetSnapshot {
            url: sanitized_url,
            checked_at: 0,
            providers: None,
        };
    }

    let mut configured: HashSet<UsageProviderKind> = HashSet::new();
    let mut merged: Vec<(String, UsageLimitAccount)> = Vec::new();
    let mut index_by_key: HashMap<String, usize> = HashMap::new();

    for env in environments {
        for p in &env.configured_widget_providers {
            if UsageProviderKind::TRACKED_WIDGET_PROVIDERS.contains(p) {
                configured.insert(*p);
            }
        }
        for account in &env.limits {
            if !UsageProviderKind::TRACKED_WIDGET_PROVIDERS.contains(&account.provider) {
                continue;
            }
            let key = format!(
                "{}:{}",
                account.provider.id(),
                account.id.trim().to_ascii_lowercase()
            );
            if let Some(&idx) = index_by_key.get(&key) {
                let existing = &merged[idx].1;
                let existing_obs = existing.checked_at_epoch_ms.unwrap_or(0);
                let incoming_obs = account.checked_at_epoch_ms.unwrap_or(0);
                let mut winner = if incoming_obs > existing_obs {
                    account.clone()
                } else {
                    existing.clone()
                };
                if winner.name.trim().is_empty() {
                    if !existing.name.trim().is_empty() {
                        winner.name = existing.name.clone();
                    } else if !account.name.trim().is_empty() {
                        winner.name = account.name.clone();
                    }
                }
                if winner.email.is_none() {
                    winner.email = existing.email.clone().or_else(|| account.email.clone());
                }
                if winner.accent_hex.is_none() {
                    winner.accent_hex = existing
                        .accent_hex
                        .clone()
                        .or_else(|| account.accent_hex.clone());
                }
                winner.aggregated =
                    existing.is_counted_for_widget() || account.is_counted_for_widget();
                merged[idx].1 = winner;
            } else {
                let idx = merged.len();
                index_by_key.insert(key.clone(), idx);
                merged.push((key, account.clone()));
            }
        }
    }

    let tracked_accounts: Vec<UsageLimitAccount> = merged.into_iter().map(|(_, a)| a).collect();
    if !environments.iter().any(|e| e.connected)
        && tracked_accounts.is_empty()
        && configured.is_empty()
    {
        return WidgetSnapshot {
            url: sanitized_url,
            checked_at: 0,
            providers: None,
        };
    }

    let counted_observed: Vec<i64> = tracked_accounts
        .iter()
        .filter(|a| a.is_counted_for_widget())
        .map(|a| a.checked_at_epoch_ms.unwrap_or(0))
        .collect();
    let global_checked_at =
        if !counted_observed.is_empty() && counted_observed.iter().all(|&t| t > 0) {
            counted_observed.into_iter().min().unwrap_or(0)
        } else {
            0
        };

    let limit_per_provider = max_windows_per_provider.max(1) as usize;
    let providers: Vec<WidgetProviderState> = UsageProviderKind::TRACKED_WIDGET_PROVIDERS
        .iter()
        .copied()
        .filter(|p| configured.contains(p) || tracked_accounts.iter().any(|a| a.provider == *p))
        .map(|provider| {
            let accts: Vec<&UsageLimitAccount> = tracked_accounts
                .iter()
                .filter(|a| a.provider == provider)
                .collect();
            build_widget_provider_state(
                provider,
                &accts,
                now_epoch_ms,
                limit_per_provider,
                include_account_breakdown,
                clock,
            )
        })
        .collect();

    WidgetSnapshot {
        url: sanitized_url,
        checked_at: global_checked_at,
        providers: Some(providers),
    }
}

fn pool_key(provider: UsageProviderKind, window: &UsageLimitWindow) -> String {
    if provider == UsageProviderKind::Codex {
        window.kind.wire_name().to_owned()
    } else {
        format!("{}:{}", window.kind.wire_name(), window.id)
    }
}

fn build_widget_provider_state(
    provider: UsageProviderKind,
    accounts: &[&UsageLimitAccount],
    now_epoch_ms: i64,
    max_windows: usize,
    include_account_breakdown: bool,
    clock: WidgetClock<'_>,
) -> WidgetProviderState {
    let name = provider.widget_label().to_owned();
    if accounts.is_empty() {
        return WidgetProviderState {
            name,
            detail: "No limits available".to_owned(),
            windows: Vec::new(),
            expires_at: 0,
            total_windows: 0,
        };
    }

    let order_window = accounts
        .iter()
        .flat_map(|a| a.windows.iter())
        .min_by(|a, b| {
            a.kind
                .sort_rank()
                .cmp(&b.kind.sort_rank())
                .then_with(|| a.id.cmp(&b.id))
        });

    let mut sorted_accounts: Vec<&UsageLimitAccount> = accounts.to_vec();
    sorted_accounts.sort_by(|a, b| {
        let reset_a = order_window
            .and_then(|target| {
                let target_pk = pool_key(provider, target);
                a.windows
                    .iter()
                    .find(|w| pool_key(provider, w) == target_pk)
                    .and_then(|w| w.resets_at_epoch_ms)
            })
            .unwrap_or(i64::MAX);
        let reset_b = order_window
            .and_then(|target| {
                let target_pk = pool_key(provider, target);
                b.windows
                    .iter()
                    .find(|w| pool_key(provider, w) == target_pk)
                    .and_then(|w| w.resets_at_epoch_ms)
            })
            .unwrap_or(i64::MAX);
        let label_a = if !a.name.trim().is_empty() {
            a.name.to_ascii_lowercase()
        } else {
            a.email
                .as_deref()
                .unwrap_or(a.id.as_str())
                .to_ascii_lowercase()
        };
        let label_b = if !b.name.trim().is_empty() {
            b.name.to_ascii_lowercase()
        } else {
            b.email
                .as_deref()
                .unwrap_or(b.id.as_str())
                .to_ascii_lowercase()
        };
        reset_a
            .cmp(&reset_b)
            .then_with(|| label_a.cmp(&label_b))
            .then_with(|| a.id.cmp(&b.id))
    });

    let mut group_order: Vec<String> = Vec::new();
    let mut grouped: HashMap<String, Vec<(&UsageLimitAccount, &UsageLimitWindow)>> = HashMap::new();
    for acct in &sorted_accounts {
        for window in &acct.windows {
            let base_key = pool_key(provider, window);
            let key = if grouped
                .get(&base_key)
                .is_some_and(|list| list.iter().any(|(a, _)| a.id == acct.id))
            {
                format!("{}:{}", window.kind.wire_name(), window.id)
            } else {
                base_key
            };
            if !grouped.contains_key(&key) {
                group_order.push(key.clone());
            }
            grouped.entry(key).or_default().push((acct, window));
        }
    }

    let weekly_spent_ids: HashSet<&str> = sorted_accounts
        .iter()
        .filter(|acct| {
            acct.windows
                .iter()
                .any(|w| w.kind == UsageLimitWindowKind::Weekly && w.used_percent >= 100.0)
        })
        .map(|acct| acct.id.as_str())
        .collect();

    struct Pooled<'a> {
        kind: UsageLimitWindowKind,
        label: String,
        remaining: i32,
        resets: Vec<(i64, bool)>,
        columns: Vec<(&'a UsageLimitAccount, Option<&'a UsageLimitWindow>)>,
    }

    let mut pooled_windows: Vec<Pooled<'_>> = Vec::new();
    for key in &group_order {
        let Some(entries) = grouped.get(key) else {
            continue;
        };
        let counted: Vec<(&UsageLimitAccount, &UsageLimitWindow)> = entries
            .iter()
            .copied()
            .filter(|(a, _)| a.is_counted_for_widget())
            .collect();
        let Some((_, first_window)) = counted.first() else {
            continue;
        };
        let mut used_vals: Vec<f64> = counted
            .iter()
            .map(|(acct, win)| {
                let weekly_blocked = win.kind == UsageLimitWindowKind::Session
                    && weekly_spent_ids.contains(acct.id.as_str());
                if weekly_blocked {
                    100.0
                } else {
                    win.used_percent.clamp(0.0, 100.0)
                }
            })
            .collect();
        used_vals.sort_by(|a, b| a.total_cmp(b));
        let avg_used = used_vals.iter().sum::<f64>() / (used_vals.len() as f64);
        let remaining = ((100.0 - avg_used).round() as i32).clamp(0, 100);

        let mut resets: Vec<(i64, bool)> = counted
            .iter()
            .filter_map(|(acct, win)| {
                let at = win.resets_at_epoch_ms?;
                let obs = acct.checked_at_epoch_ms.unwrap_or(0);
                let upcoming = obs > 0 && at > obs;
                Some((at, upcoming))
            })
            .collect();
        resets.sort_by_key(|(at, _)| *at);

        let by_id: HashMap<&str, &UsageLimitWindow> =
            entries.iter().map(|(a, w)| (a.id.as_str(), *w)).collect();
        let columns = sorted_accounts
            .iter()
            .map(|acct| (*acct, by_id.get(acct.id.as_str()).copied()))
            .collect();

        pooled_windows.push(Pooled {
            kind: first_window.kind,
            label: first_window.label.clone(),
            remaining,
            resets,
            columns,
        });
    }

    if pooled_windows.is_empty() {
        return WidgetProviderState {
            name,
            detail: "No limits available".to_owned(),
            windows: Vec::new(),
            expires_at: 0,
            total_windows: 0,
        };
    }

    let counted_obs: Vec<i64> = sorted_accounts
        .iter()
        .filter(|a| a.is_counted_for_widget())
        .map(|a| a.checked_at_epoch_ms.unwrap_or(0))
        .collect();
    let checked_at = if !counted_obs.is_empty() && counted_obs.iter().all(|&t| t > 0) {
        counted_obs.into_iter().min().unwrap_or(0)
    } else {
        0
    };
    let earliest_reset = pooled_windows
        .iter()
        .flat_map(|p| p.resets.iter())
        .filter(|(_, upcoming)| *upcoming)
        .map(|(at, _)| *at)
        .min()
        .unwrap_or(i64::MAX);
    let expires_at = if checked_at > 0 {
        checked_at
            .saturating_add(SNAPSHOT_MAX_AGE_MS)
            .min(earliest_reset)
    } else {
        0
    };
    if expires_at <= 0 || expires_at <= now_epoch_ms {
        return WidgetProviderState {
            name,
            detail: "Open GOAT to refresh".to_owned(),
            windows: Vec::new(),
            expires_at: 0,
            total_windows: 0,
        };
    }

    let mut order_indices: Vec<usize> = (0..pooled_windows.len()).collect();
    order_indices.sort_by(|&ia, &ib| {
        let a = &pooled_windows[ia];
        let b = &pooled_windows[ib];
        a.remaining
            .cmp(&b.remaining)
            .then_with(|| a.kind.sort_rank().cmp(&b.kind.sort_rank()))
            .then_with(|| a.label.cmp(&b.label))
    });

    let mut selected_indices: Vec<usize> = Vec::new();
    if let Some(&idx) = order_indices
        .iter()
        .find(|&&i| pooled_windows[i].kind == UsageLimitWindowKind::Session)
    {
        selected_indices.push(idx);
    }
    if let Some(&idx) = order_indices
        .iter()
        .find(|&&i| pooled_windows[i].kind == UsageLimitWindowKind::Weekly)
        && !selected_indices.contains(&idx)
    {
        selected_indices.push(idx);
    }
    for idx in order_indices {
        if !selected_indices.contains(&idx) {
            selected_indices.push(idx);
        }
    }
    selected_indices.truncate(max_windows);
    selected_indices.sort_by(|&ia, &ib| {
        let a = &pooled_windows[ia];
        let b = &pooled_windows[ib];
        a.kind
            .sort_rank()
            .cmp(&b.kind.sort_rank())
            .then_with(|| a.remaining.cmp(&b.remaining))
            .then_with(|| a.label.cmp(&b.label))
    });

    let windows: Vec<WidgetWindow> = selected_indices
        .into_iter()
        .map(|i| {
            let pooled = &pooled_windows[i];
            let (reset_line, resets_at_epoch_ms, is_upcoming_reset) = match pooled.resets.first() {
                None => ("Reset time unavailable".to_owned(), None, false),
                Some(&(at, upcoming)) => {
                    let formatted = clock.format(at);
                    let prefix = if upcoming { "Next reset" } else { "Reset" };
                    (format!("{prefix} {formatted}"), Some(at), upcoming)
                }
            };
            let accounts = if include_account_breakdown && (2..=5).contains(&pooled.columns.len()) {
                derive_widget_account_labels(&pooled.columns)
            } else {
                Vec::new()
            };
            WidgetWindow {
                kind: pooled.kind,
                label: pooled.label.clone(),
                remaining: pooled.remaining,
                is_low_remaining: pooled.remaining <= LOW_REMAINING_THRESHOLD,
                reset: reset_line,
                resets_at_epoch_ms,
                is_upcoming_reset,
                accounts,
            }
        })
        .collect();

    let detail = if sorted_accounts.len() > 1 {
        format!("{} accounts · pooled", sorted_accounts.len())
    } else {
        "Subscription remaining".to_owned()
    };

    WidgetProviderState {
        name,
        detail,
        windows,
        expires_at,
        total_windows: i32::try_from(pooled_windows.len()).unwrap_or(i32::MAX),
    }
}

fn derive_widget_account_labels(
    columns: &[(&UsageLimitAccount, Option<&UsageLimitWindow>)],
) -> Vec<WidgetAccount> {
    let mut used_names: HashSet<String> = HashSet::new();
    let mut slots: Vec<Option<WidgetAccount>> = vec![None; columns.len()];
    let mut indexed: Vec<(usize, &UsageLimitAccount, Option<&UsageLimitWindow>)> = columns
        .iter()
        .enumerate()
        .map(|(i, (a, w))| (i, *a, *w))
        .collect();
    indexed.sort_by(|a, b| b.1.id.cmp(&a.1.id));

    for (display_idx, acct, win) in indexed {
        let base = base_widget_account_label(&acct.name, acct.email.as_deref());
        let mut candidate = base.clone();
        let mut suffix = 2_u32;
        while !used_names.insert(candidate.clone()) {
            candidate = format!("{base}{suffix}");
            suffix = suffix.saturating_add(1);
        }
        slots[display_idx] = Some(WidgetAccount {
            name: candidate,
            color: acct
                .accent_hex
                .as_deref()
                .map(str::trim)
                .filter(|c| is_valid_hex_color(c))
                .map(ToOwned::to_owned),
            remaining: win.map(|w| w.remaining_percent),
        });
    }
    slots.into_iter().flatten().collect()
}

fn base_widget_account_label(display_name: &str, email: Option<&str>) -> String {
    let trimmed = display_name.trim();
    if !trimmed.is_empty() && !trimmed.contains('@') {
        return trimmed.to_owned();
    }
    let source = email
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(trimmed);
    if let Some((local, domain)) = source.split_once('@')
        && let Some(d_first) = domain.chars().next()
    {
        let l_first = local
            .chars()
            .next()
            .map(|c| c.to_string())
            .unwrap_or_default();
        return format!("{l_first}{d_first}").to_ascii_uppercase();
    }
    "Account".to_owned()
}
