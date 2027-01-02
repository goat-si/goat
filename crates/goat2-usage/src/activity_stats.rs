//! Local activity statistics: calendar heatmap, ISO-Monday weekly streaks, peak-hour rhythm,
//! Hamilton-rounded percentage shares, epoch-invalidated warm cache, and deterministic
//! chronological turn-telemetry ordering.
//!
//! Pure data and algorithms only (`serde` / `serde_json`), with zero I/O or system clock access.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use serde::{Deserialize, Serialize};

use crate::time::{civil_from_days, days_from_civil};

/// Current schema version for serialized [`ActivityStatsWarmCache`] payloads.
pub const ACTIVITY_STATS_CACHE_VERSION: u32 = 1;
/// Default number of trailing local calendar days included in a heatmap (12 weeks).
pub const DEFAULT_HEATMAP_DAYS: u32 = 84;
/// Upper bound on requested heatmap window days to keep memory and rendering bounded.
pub const MAX_HEATMAP_DAYS: u32 = 366 * 5;

/// A proleptic Gregorian local calendar date (`YYYY-MM-DD`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct LocalDate {
    pub year: i32,
    pub month: u8,
    pub day: u8,
}

impl LocalDate {
    /// Construct a validated calendar date, returning `None` for impossible dates.
    pub fn new(year: i32, month: u8, day: u8) -> Option<Self> {
        if !(1..=12).contains(&month) {
            return None;
        }
        let max_day = days_in_month(year, month);
        if !(1..=max_day).contains(&day) {
            return None;
        }
        Some(Self { year, month, day })
    }

    /// Parse a strict `YYYY-MM-DD` ASCII calendar date.
    pub fn parse_ymd(raw: &str) -> Option<Self> {
        let bytes = raw.as_bytes();
        if bytes.len() != 10 || bytes[4] != b'-' || bytes[7] != b'-' {
            return None;
        }
        if !bytes[0..4].iter().all(u8::is_ascii_digit)
            || !bytes[5..7].iter().all(u8::is_ascii_digit)
            || !bytes[8..10].iter().all(u8::is_ascii_digit)
        {
            return None;
        }
        let year = raw[0..4].parse::<i32>().ok()?;
        let month = raw[5..7].parse::<u8>().ok()?;
        let day = raw[8..10].parse::<u8>().ok()?;
        Self::new(year, month, day)
    }

    /// Signed whole days since the Unix epoch (`1970-01-01 == 0`).
    pub fn days_since_epoch(self) -> i64 {
        days_from_civil(
            i64::from(self.year),
            i64::from(self.month),
            i64::from(self.day),
        )
    }

    /// Reconstruct a calendar date from signed days since `1970-01-01`.
    pub fn from_days_since_epoch(days: i64) -> Self {
        let (year, month, day) = civil_from_days(days);
        Self {
            year: year as i32,
            month: month as u8,
            day: day as u8,
        }
    }

    /// Shift this date by `delta_days` calendar days.
    pub fn add_days(self, delta_days: i64) -> Self {
        Self::from_days_since_epoch(self.days_since_epoch().saturating_add(delta_days))
    }

    /// Zero-based ISO weekday index: Monday = `0`, Tuesday = `1`, ..., Sunday = `6`.
    pub fn iso_weekday_mon0(self) -> u8 {
        // 1970-01-01 was a Thursday (index 3 when Monday == 0).
        (self.days_since_epoch() + 3).rem_euclid(7) as u8
    }

    /// Monday starting the ISO-8601 week containing this date.
    pub fn iso_monday_week_start(self) -> Self {
        let offset = i64::from(self.iso_weekday_mon0());
        Self::from_days_since_epoch(self.days_since_epoch() - offset)
    }

    /// ISO-8601 week identifier (`YYYY-Www`), where the week belongs to its Thursday's year.
    pub fn iso_week_key(self) -> String {
        let monday = self.iso_monday_week_start();
        let thursday = monday.add_days(3);
        let jan1_days = days_from_civil(i64::from(thursday.year), 1, 1);
        let doy_zero = thursday.days_since_epoch() - jan1_days;
        let week_num = (doy_zero / 7) + 1;
        format!("{:04}-W{week_num:02}", thursday.year)
    }

    /// Canonical `YYYY-MM-DD` string.
    pub fn format_ymd(self) -> String {
        format!("{:04}-{:02}-{:02}", self.year, self.month, self.day)
    }
}

impl fmt::Display for LocalDate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:04}-{:02}-{:02}", self.year, self.month, self.day)
    }
}

fn is_leap_year(year: i32) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

fn days_in_month(year: i32, month: u8) -> u8 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if is_leap_year(year) {
                29
            } else {
                28
            }
        }
        _ => 0,
    }
}

/// Convert UTC epoch milliseconds plus a fixed local offset in seconds into `(LocalDate, hour)`.
pub fn local_date_and_hour_from_utc_ms(utc_ms: i64, utc_offset_secs: i32) -> (LocalDate, u8) {
    let local_ms = utc_ms.saturating_add(i64::from(utc_offset_secs).saturating_mul(1000));
    let local_secs = local_ms.div_euclid(1000);
    let days = local_secs.div_euclid(86_400);
    let secs_of_day = local_secs.rem_euclid(86_400);
    let hour = (secs_of_day / 3600) as u8;
    (LocalDate::from_days_since_epoch(days), hour)
}

/// One normalized local thread activity observation fed into [`compute_local_activity_stats`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActivityRecord {
    pub thread_id: String,
    pub local_date: LocalDate,
    /// Local hour of day (`0..=23`). Values >= 24 are clamped modulo 24.
    pub local_hour: u8,
    pub surface: String,
    pub model: String,
    pub tokens: u64,
}

impl ActivityRecord {
    /// Build a record from a UTC millisecond timestamp and local UTC offset in seconds.
    pub fn from_utc_ms(
        thread_id: impl Into<String>,
        utc_ms: i64,
        utc_offset_secs: i32,
        surface: impl Into<String>,
        model: impl Into<String>,
        tokens: u64,
    ) -> Self {
        let (local_date, local_hour) = local_date_and_hour_from_utc_ms(utc_ms, utc_offset_secs);
        Self {
            thread_id: thread_id.into(),
            local_date,
            local_hour,
            surface: surface.into(),
            model: model.into(),
            tokens,
        }
    }
}

/// A single local calendar day cell in [`ActivityHeatmap`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HeatmapDay {
    pub date: String,
    pub count: u64,
    pub threads: u64,
    pub tokens: u64,
    /// Relative intensity level (`0` = empty, `1..=4` = quartile buckets against max daily count).
    pub level: u8,
}

/// Dense trailing calendar heatmap ending on `end_date`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActivityHeatmap {
    pub start_date: String,
    pub end_date: String,
    pub total_days: u32,
    pub active_days: u32,
    pub max_daily_count: u64,
    pub days: Vec<HeatmapDay>,
}

/// ISO-Monday weekly streak and daily streak metrics.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActivityStreaks {
    /// Consecutive active ISO-Monday weeks ending at the current or immediately preceding week.
    pub current_weeks: u32,
    /// Longest run of consecutive active ISO-Monday weeks across the full record set.
    pub longest_weeks: u32,
    /// Total distinct active ISO-Monday weeks across the full record set.
    pub active_weeks: u32,
    /// Whether the reference date's own ISO-Monday week has at least one activity event.
    pub current_week_active: bool,
    /// Monday (`YYYY-MM-DD`) of the reference date's ISO week.
    pub current_week_start: String,
    /// ISO-8601 week key (`YYYY-Www`) of the reference date.
    pub current_iso_week: String,
    /// Consecutive active local calendar days ending on today or yesterday.
    pub current_days: u32,
    /// Longest run of consecutive active local calendar days across the full record set.
    pub longest_days: u32,
}

/// One Hamilton-rounded share entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShareEntry {
    pub label: String,
    pub count: u64,
    /// Whole percentage (`0..=100`). Non-empty shares sum strictly to `100`.
    pub percent: u8,
}

/// Peak-hour and 4-period local rhythm breakdown.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PeakHourRhythm {
    pub hourly_counts: [u64; 24],
    pub peak_hour: Option<u8>,
    pub peak_hour_count: u64,
    /// Hamilton-rounded shares across `night` (00-05), `morning` (06-11), `afternoon` (12-17), `evening` (18-23).
    pub period_shares: Vec<ShareEntry>,
}

/// Complete local activity statistics snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalActivityStats {
    pub reference_date: String,
    pub total_events: u64,
    pub total_threads: u64,
    pub total_tokens: u64,
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub unreadable_logs: u64,
    pub heatmap: ActivityHeatmap,
    pub streaks: ActivityStreaks,
    pub rhythm: PeakHourRhythm,
    pub surface_shares: Vec<ShareEntry>,
    pub model_shares: Vec<ShareEntry>,
}

fn is_zero_u64(v: &u64) -> bool {
    *v == 0
}

/// Hamilton (largest-remainder) integer percentage rounding using exact `u128` arithmetic.
///
/// Guarantees:
/// - When the sum of positive counts is `> 0`, the returned `percent` values sum strictly to `100`.
/// - Zero-count items are excluded; an empty or all-zero input returns an empty `Vec`.
/// - Remainder ties break deterministically by `count DESC`, then `label ASC`.
pub fn hamilton_shares<K: AsRef<str>>(items: &[(K, u64)]) -> Vec<ShareEntry> {
    let mut merged: BTreeMap<String, u64> = BTreeMap::new();
    for (label, count) in items {
        if *count == 0 {
            continue;
        }
        let key = normalize_label(label.as_ref());
        let entry = merged.entry(key).or_insert(0);
        *entry = entry.saturating_add(*count);
    }
    if merged.is_empty() {
        return Vec::new();
    }

    let total: u128 = merged.values().map(|&c| u128::from(c)).sum();
    if total == 0 {
        return Vec::new();
    }

    struct Bucket {
        label: String,
        count: u64,
        floor_pct: u8,
        remainder: u128,
    }

    let mut buckets: Vec<Bucket> = Vec::with_capacity(merged.len());
    let mut floor_sum: u16 = 0;
    for (label, count) in merged {
        let scaled = u128::from(count).saturating_mul(100);
        let floor_pct = (scaled / total) as u8;
        let remainder = scaled % total;
        floor_sum = floor_sum.saturating_add(u16::from(floor_pct));
        buckets.push(Bucket {
            label,
            count,
            floor_pct,
            remainder,
        });
    }

    let leftover = usize::from(100u16.saturating_sub(floor_sum));
    let mut order: Vec<usize> = (0..buckets.len()).collect();
    order.sort_by(|&a, &b| {
        let ba = &buckets[a];
        let bb = &buckets[b];
        bb.remainder
            .cmp(&ba.remainder)
            .then_with(|| bb.count.cmp(&ba.count))
            .then_with(|| ba.label.cmp(&bb.label))
    });
    for idx in order.into_iter().take(leftover) {
        buckets[idx].floor_pct = buckets[idx].floor_pct.saturating_add(1);
    }

    let mut out: Vec<ShareEntry> = buckets
        .into_iter()
        .map(|b| ShareEntry {
            label: b.label,
            count: b.count,
            percent: b.floor_pct,
        })
        .collect();
    out.sort_by(|a, b| {
        b.count
            .cmp(&a.count)
            .then_with(|| b.percent.cmp(&a.percent))
            .then_with(|| a.label.cmp(&b.label))
    });
    out
}

fn normalize_label(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        "unknown".to_owned()
    } else {
        trimmed.to_owned()
    }
}

/// Compute local calendar heatmap, ISO-Monday weekly streaks, peak-hour rhythm, and
/// Hamilton-rounded surface/model shares over `records` anchored at `reference_date`.
pub fn compute_local_activity_stats(
    records: &[ActivityRecord],
    reference_date: LocalDate,
    window_days: u32,
) -> LocalActivityStats {
    let clamped_days = window_days.clamp(1, MAX_HEATMAP_DAYS);
    let end_days = reference_date.days_since_epoch();
    let start_days = end_days - i64::from(clamped_days - 1);

    let mut day_counts: BTreeMap<i64, (u64, BTreeSet<&str>, u64)> = BTreeMap::new();
    let mut all_active_days: BTreeSet<i64> = BTreeSet::new();
    let mut all_active_week_mondays: BTreeSet<i64> = BTreeSet::new();
    let mut unique_threads: BTreeSet<&str> = BTreeSet::new();
    let mut hourly_counts = [0u64; 24];
    let mut surface_counts: BTreeMap<String, u64> = BTreeMap::new();
    let mut model_counts: BTreeMap<String, u64> = BTreeMap::new();
    let mut total_tokens: u64 = 0;

    for record in records {
        let day_num = record.local_date.days_since_epoch();
        all_active_days.insert(day_num);
        let week_monday = record.local_date.iso_monday_week_start().days_since_epoch();
        all_active_week_mondays.insert(week_monday);
        unique_threads.insert(record.thread_id.as_str());
        total_tokens = total_tokens.saturating_add(record.tokens);

        let hour_idx = usize::from(record.local_hour % 24);
        hourly_counts[hour_idx] = hourly_counts[hour_idx].saturating_add(1);

        let surface = normalize_label(&record.surface);
        *surface_counts.entry(surface).or_insert(0) += 1;

        let model = normalize_label(&record.model);
        *model_counts.entry(model).or_insert(0) += 1;

        if day_num >= start_days && day_num <= end_days {
            let entry = day_counts
                .entry(day_num)
                .or_insert_with(|| (0, BTreeSet::new(), 0));
            entry.0 = entry.0.saturating_add(1);
            entry.1.insert(record.thread_id.as_str());
            entry.2 = entry.2.saturating_add(record.tokens);
        }
    }

    let max_daily_count = day_counts
        .values()
        .map(|(count, _, _)| *count)
        .max()
        .unwrap_or(0);
    let mut days = Vec::with_capacity(clamped_days as usize);
    let mut active_days = 0u32;
    for day_num in start_days..=end_days {
        let date = LocalDate::from_days_since_epoch(day_num).format_ymd();
        let (count, threads, tokens) = match day_counts.get(&day_num) {
            Some((c, t, tok)) => (*c, t.len() as u64, *tok),
            None => (0, 0, 0),
        };
        if count > 0 {
            active_days += 1;
        }
        let level = heatmap_level(count, max_daily_count);
        days.push(HeatmapDay {
            date,
            count,
            threads,
            tokens,
            level,
        });
    }

    let heatmap = ActivityHeatmap {
        start_date: LocalDate::from_days_since_epoch(start_days).format_ymd(),
        end_date: reference_date.format_ymd(),
        total_days: clamped_days,
        active_days,
        max_daily_count,
        days,
    };

    let streaks = compute_streaks(&all_active_days, &all_active_week_mondays, reference_date);
    let rhythm = compute_rhythm(hourly_counts);

    let surface_pairs: Vec<(String, u64)> = surface_counts.into_iter().collect();
    let model_pairs: Vec<(String, u64)> = model_counts.into_iter().collect();

    LocalActivityStats {
        reference_date: reference_date.format_ymd(),
        total_events: records.len() as u64,
        total_threads: unique_threads.len() as u64,
        total_tokens,
        unreadable_logs: 0,
        heatmap,
        streaks,
        rhythm,
        surface_shares: hamilton_shares(&surface_pairs),
        model_shares: hamilton_shares(&model_pairs),
    }
}

fn heatmap_level(count: u64, max_daily_count: u64) -> u8 {
    if count == 0 || max_daily_count == 0 {
        return 0;
    }
    let scaled = u128::from(count).saturating_mul(4);
    let denom = u128::from(max_daily_count);
    let level = scaled.div_ceil(denom).clamp(1, 4);
    level as u8
}

fn compute_streaks(
    active_days: &BTreeSet<i64>,
    active_week_mondays: &BTreeSet<i64>,
    reference_date: LocalDate,
) -> ActivityStreaks {
    let ref_week_monday = reference_date.iso_monday_week_start();
    let ref_week_days = ref_week_monday.days_since_epoch();
    let current_week_active = active_week_mondays.contains(&ref_week_days);

    let (current_weeks, longest_weeks) =
        compute_stepped_streak(active_week_mondays, ref_week_days, 7);
    let (current_days, longest_days) =
        compute_stepped_streak(active_days, reference_date.days_since_epoch(), 1);

    ActivityStreaks {
        current_weeks,
        longest_weeks,
        active_weeks: u32::try_from(active_week_mondays.len()).unwrap_or(u32::MAX),
        current_week_active,
        current_week_start: ref_week_monday.format_ymd(),
        current_iso_week: reference_date.iso_week_key(),
        current_days,
        longest_days,
    }
}

/// Compute `(current_streak, longest_streak)` over sorted integer buckets spaced by `step`.
///
/// The current streak anchors at `reference` when active, otherwise grants a single-period grace
/// anchor at `reference - step` so a streak stays alive before the current period ends.
fn compute_stepped_streak(buckets: &BTreeSet<i64>, reference: i64, step: i64) -> (u32, u32) {
    if buckets.is_empty() {
        return (0, 0);
    }

    let mut longest = 0u32;
    let mut run = 0u32;
    let mut prev: Option<i64> = None;
    for &value in buckets {
        if prev.is_some_and(|p| value == p + step) {
            run = run.saturating_add(1);
        } else {
            run = 1;
        }
        longest = longest.max(run);
        prev = Some(value);
    }

    let anchor = if buckets.contains(&reference) {
        Some(reference)
    } else if buckets.contains(&(reference - step)) {
        Some(reference - step)
    } else {
        None
    };

    let mut current = 0u32;
    if let Some(mut cursor) = anchor {
        while buckets.contains(&cursor) {
            current = current.saturating_add(1);
            cursor -= step;
        }
    }

    (current, longest)
}

fn compute_rhythm(hourly_counts: [u64; 24]) -> PeakHourRhythm {
    let mut peak_hour: Option<u8> = None;
    let mut peak_hour_count: u64 = 0;
    for (hour, &count) in hourly_counts.iter().enumerate() {
        if count > peak_hour_count {
            peak_hour_count = count;
            peak_hour = Some(hour as u8);
        }
    }

    let night: u64 = hourly_counts[0..6].iter().copied().sum();
    let morning: u64 = hourly_counts[6..12].iter().copied().sum();
    let afternoon: u64 = hourly_counts[12..18].iter().copied().sum();
    let evening: u64 = hourly_counts[18..24].iter().copied().sum();

    let period_shares = hamilton_shares(&[
        ("night", night),
        ("morning", morning),
        ("afternoon", afternoon),
        ("evening", evening),
    ]);

    PeakHourRhythm {
        hourly_counts,
        peak_hour,
        peak_hour_count,
        period_shares,
    }
}

/// Serializable epoch-invalidated warm cache entry for [`LocalActivityStats`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActivityStatsCacheEntry {
    pub schema_version: u32,
    pub epoch: String,
    pub tz_key: String,
    pub window_days: u32,
    pub reference_date: LocalDate,
    pub stats: LocalActivityStats,
}

/// In-memory and disk-serializable warm cache invalidated whenever the source epoch, timezone,
/// window, reference date, or schema version changes.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActivityStatsWarmCache {
    pub entry: Option<ActivityStatsCacheEntry>,
}

impl ActivityStatsWarmCache {
    fn matches(
        &self,
        epoch: &str,
        tz_key: &str,
        window_days: u32,
        reference_date: LocalDate,
    ) -> bool {
        let Some(entry) = self.entry.as_ref() else {
            return false;
        };
        let clamped = window_days.clamp(1, MAX_HEATMAP_DAYS);
        entry.schema_version == ACTIVITY_STATS_CACHE_VERSION
            && !epoch.is_empty()
            && !tz_key.is_empty()
            && entry.epoch == epoch
            && entry.tz_key == tz_key
            && entry.window_days == clamped
            && entry.reference_date == reference_date
    }

    /// Return the cached stats only if schema version, epoch, timezone, window, and reference date match.
    pub fn get(
        &self,
        epoch: &str,
        tz_key: &str,
        window_days: u32,
        reference_date: LocalDate,
    ) -> Option<&LocalActivityStats> {
        if self.matches(epoch, tz_key, window_days, reference_date) {
            self.entry.as_ref().map(|entry| &entry.stats)
        } else {
            None
        }
    }

    /// Replace the cached entry for `(epoch, tz_key, window_days, reference_date)`.
    pub fn put(
        &mut self,
        epoch: impl Into<String>,
        tz_key: impl Into<String>,
        window_days: u32,
        reference_date: LocalDate,
        stats: LocalActivityStats,
    ) {
        self.entry = Some(ActivityStatsCacheEntry {
            schema_version: ACTIVITY_STATS_CACHE_VERSION,
            epoch: epoch.into(),
            tz_key: tz_key.into(),
            window_days: window_days.clamp(1, MAX_HEATMAP_DAYS),
            reference_date,
            stats,
        });
    }

    /// Clear any cached snapshot.
    pub fn invalidate(&mut self) {
        self.entry = None;
    }

    /// Return cached stats (`cache_hit == true`) if the epoch and timezone match, else invoke
    /// `compute`, store the refreshed snapshot, and return it (`cache_hit == false`).
    pub fn get_or_compute<F>(
        &mut self,
        epoch: &str,
        tz_key: &str,
        window_days: u32,
        reference_date: LocalDate,
        compute: F,
    ) -> (&LocalActivityStats, bool)
    where
        F: FnOnce() -> LocalActivityStats,
    {
        let hit = self.matches(epoch, tz_key, window_days, reference_date);
        if !hit {
            self.entry = None;
        }
        let entry = self.entry.get_or_insert_with(|| ActivityStatsCacheEntry {
            schema_version: ACTIVITY_STATS_CACHE_VERSION,
            epoch: epoch.to_owned(),
            tz_key: tz_key.to_owned(),
            window_days: window_days.clamp(1, MAX_HEATMAP_DAYS),
            reference_date,
            stats: compute(),
        });
        (&entry.stats, hit)
    }
}

/// One chronological per-turn token telemetry observation with deterministic tie-guard keys.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnPromptTokenRecord {
    pub session_id: String,
    pub turn_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// UTC epoch milliseconds when known (`None` sorts deterministically after timed turns).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timestamp_ms: Option<i64>,
    /// Sub-millisecond nanosecond tie-breaker (`0..1_000_000`).
    #[serde(default)]
    pub timestamp_subms_nanos: u32,
    /// Monotonic per-session or cursor sequence number for deterministic tie-breaking.
    pub turn_seq: i64,
    /// SQLite rowid or source row ordinal as final deterministic tie guard.
    pub source_rowid: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dedup_key: Option<String>,
    pub prompt_tokens: u64,
    pub input_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_write_tokens: u64,
    pub output_tokens: u64,
    pub reasoning_tokens: u64,
}

/// Strict total chronological ordering with multi-key deterministic tie guards.
pub fn cmp_turn_telemetry_chronological(
    a: &TurnPromptTokenRecord,
    b: &TurnPromptTokenRecord,
) -> Ordering {
    let a_missing_ts = a.timestamp_ms.is_none();
    let b_missing_ts = b.timestamp_ms.is_none();
    a_missing_ts
        .cmp(&b_missing_ts)
        .then_with(|| a.timestamp_ms.cmp(&b.timestamp_ms))
        .then_with(|| a.timestamp_subms_nanos.cmp(&b.timestamp_subms_nanos))
        .then_with(|| a.turn_seq.cmp(&b.turn_seq))
        .then_with(|| a.session_id.cmp(&b.session_id))
        .then_with(|| a.turn_id.cmp(&b.turn_id))
        .then_with(|| a.source_rowid.cmp(&b.source_rowid))
}

/// Sort per-turn token telemetry chronologically using [`cmp_turn_telemetry_chronological`]
/// and deterministically deduplicate matching non-empty `dedup_key` entries by merging
/// element-wise maximum token counts (matching usage ledger dedup semantics).
pub fn normalize_turn_telemetry(
    mut records: Vec<TurnPromptTokenRecord>,
) -> Vec<TurnPromptTokenRecord> {
    records.sort_by(cmp_turn_telemetry_chronological);
    let mut seen_dedup: BTreeMap<(String, String), usize> = BTreeMap::new();
    let mut out: Vec<TurnPromptTokenRecord> = Vec::with_capacity(records.len());

    for record in records {
        if let Some(key) = record
            .dedup_key
            .as_deref()
            .map(str::trim)
            .filter(|k| !k.is_empty())
        {
            let provider = record.provider.as_deref().unwrap_or("").to_owned();
            let composite = (provider, key.to_owned());
            if let Some(&idx) = seen_dedup.get(&composite) {
                merge_duplicate_turn(&mut out[idx], record);
                continue;
            }
            seen_dedup.insert(composite, out.len());
        }
        out.push(record);
    }

    out.sort_by(cmp_turn_telemetry_chronological);
    out
}

fn merge_duplicate_turn(existing: &mut TurnPromptTokenRecord, incoming: TurnPromptTokenRecord) {
    let input_tokens = existing.input_tokens.max(incoming.input_tokens);
    let cache_read_tokens = existing.cache_read_tokens.max(incoming.cache_read_tokens);
    let cache_write_tokens = existing.cache_write_tokens.max(incoming.cache_write_tokens);
    let breakdown_prompt = input_tokens
        .saturating_add(cache_read_tokens)
        .saturating_add(cache_write_tokens);
    let prompt_tokens = existing
        .prompt_tokens
        .max(incoming.prompt_tokens)
        .max(breakdown_prompt);
    let output_tokens = existing.output_tokens.max(incoming.output_tokens);
    let reasoning_tokens = existing.reasoning_tokens.max(incoming.reasoning_tokens);
    *existing = TurnPromptTokenRecord {
        prompt_tokens,
        input_tokens,
        cache_read_tokens,
        cache_write_tokens,
        output_tokens,
        reasoning_tokens,
        ..incoming
    };
}

/// Aggregate summary over chronological per-turn `promptTokens` telemetry records.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnPromptTokenSummary {
    pub turns: u64,
    pub total_prompt_tokens: u64,
    pub avg_prompt_tokens: u64,
    pub max_prompt_tokens: u64,
    pub latest_prompt_tokens: Option<u64>,
    pub total_output_tokens: u64,
}

/// Compute aggregate prompt-token metrics from already-normalized chronological turns.
///
/// `latest_prompt_tokens` selects the newest timed turn (falling back to the last turn only when
/// every turn is undated) so undated rows cannot hijack the latest reading.
pub fn summarize_turn_telemetry(turns: &[TurnPromptTokenRecord]) -> TurnPromptTokenSummary {
    if turns.is_empty() {
        return TurnPromptTokenSummary {
            turns: 0,
            total_prompt_tokens: 0,
            avg_prompt_tokens: 0,
            max_prompt_tokens: 0,
            latest_prompt_tokens: None,
            total_output_tokens: 0,
        };
    }
    let mut total_prompt: u64 = 0;
    let mut max_prompt: u64 = 0;
    let mut total_output: u64 = 0;
    for turn in turns {
        total_prompt = total_prompt.saturating_add(turn.prompt_tokens);
        max_prompt = max_prompt.max(turn.prompt_tokens);
        total_output = total_output.saturating_add(turn.output_tokens);
    }
    let count = turns.len() as u64;
    let latest_prompt_tokens = turns
        .iter()
        .rev()
        .find(|t| t.timestamp_ms.is_some())
        .or_else(|| turns.last())
        .map(|t| t.prompt_tokens);
    TurnPromptTokenSummary {
        turns: count,
        total_prompt_tokens: total_prompt,
        avg_prompt_tokens: total_prompt / count,
        max_prompt_tokens: max_prompt,
        latest_prompt_tokens,
        total_output_tokens: total_output,
    }
}

#[cfg(test)]
#[path = "activity_stats_tests.rs"]
mod tests;
