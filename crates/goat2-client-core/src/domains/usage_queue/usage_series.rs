//! Range windows and chart series of the Usage screens. The calendar follows
//! packages/usage-model/src/ledgerTimeline.ts.

use serde::Serialize;

use super::UsageQueueError;
use super::time::{MS_PER_DAY, epoch_ms_to_utc_components, parse_ymd_to_epoch_days};
use super::usage_fleet::{add_bucket, aggregate_fleet_usage};
use super::usage_ledger::USAGE_ALL_TIME_SINCE_DAY;
use super::usage_types::{
    UsageBucket, UsageEnvironmentSummary, UsageModelRow, UsageProviderAmount, UsageProviderKind,
    UsageTotals,
};

const ALL_MIN_COLUMNS: i64 = 30;
const MAX_COLUMNS: usize = 120;
const HEATMAP_MIN_ALL_WEEKS: i64 = 53;
const HEATMAP_MAX_WEEKS: i64 = 106;
const HEATMAP_MONTH_SPACING: i64 = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UsageRange {
    Day1,
    Days7,
    Days30,
    All,
}

impl UsageRange {
    pub fn parse(raw: &str) -> Result<Self, UsageQueueError> {
        match raw {
            "1d" => Ok(Self::Day1),
            "7d" => Ok(Self::Days7),
            "30d" => Ok(Self::Days30),
            "all" => Ok(Self::All),
            _ => Err(UsageQueueError::invalid_input("range", "unknown range")),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UsageMetric {
    Tokens,
    Cost,
}

impl UsageMetric {
    pub fn parse(raw: &str) -> Result<Self, UsageQueueError> {
        match raw {
            "tokens" => Ok(Self::Tokens),
            "cost" => Ok(Self::Cost),
            _ => Err(UsageQueueError::invalid_input("metric", "unknown metric")),
        }
    }

    fn of(self, tokens: i64, cost: f64) -> f64 {
        match self {
            Self::Tokens => tokens as f64,
            Self::Cost => cost,
        }
    }
}

/// The days a range asks for, ending with `today`, the date on the phone.
pub fn usage_range_days(
    range: UsageRange,
    today: &str,
) -> Result<(String, String), UsageQueueError> {
    let today = parse_today(today)?;
    let since = match range {
        UsageRange::Day1 => day_key(today),
        UsageRange::Days7 => day_key(today - 6),
        UsageRange::Days30 => day_key(today - 29),
        UsageRange::All => USAGE_ALL_TIME_SINCE_DAY.to_owned(),
    };
    Ok((since, day_key(today)))
}

fn parse_today(today: &str) -> Result<i64, UsageQueueError> {
    parse_ymd_to_epoch_days(today)
        .ok_or_else(|| UsageQueueError::invalid_input("today", "must be YYYY-MM-DD"))
}

/// A row with its part of the total in the chosen metric.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageShare<T> {
    #[serde(flatten)]
    pub row: T,
    pub share: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageChartSegment {
    pub provider: UsageProviderKind,
    pub value: f64,
}

/// One hour (`00` to `23`), one day, or several days of a long history.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageChartColumn {
    pub key: String,
    pub start_key: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub end_key: Option<String>,
    pub total: f64,
    pub segments: Vec<UsageChartSegment>,
}

/// One provider stacked on the ones before it, as (bottom, top) of each column.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageChartBand {
    pub provider: UsageProviderKind,
    pub points: Vec<(f64, f64)>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageHeatmapDay {
    pub date: String,
    pub total_tokens: i64,
    pub cost_usd: f64,
    pub sessions: i32,
    pub grade: u8,
    pub in_range: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageHeatmapMonth {
    /// 1 to 12.
    pub month: u8,
    pub year: i32,
    pub week: i64,
}

/// Whole weeks from Sunday to Saturday.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageHeatmap {
    pub days: Vec<UsageHeatmapDay>,
    pub weeks: i64,
    pub months: Vec<UsageHeatmapMonth>,
    pub active_days: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageSeries {
    pub totals: UsageTotals,
    pub providers: Vec<UsageShare<UsageProviderAmount>>,
    pub models: Vec<UsageShare<UsageModelRow>>,
    pub active_day_count: usize,
    pub active_hour_count: usize,
    pub hourly: bool,
    pub columns: Vec<UsageChartColumn>,
    pub bands: Vec<UsageChartBand>,
    pub scale_max: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub heatmap: Option<UsageHeatmap>,
}

/// Merges the computers and lays out the chart of one range in one metric.
pub fn project_usage_series(
    environments: &[UsageEnvironmentSummary],
    range: UsageRange,
    metric: UsageMetric,
    today: &str,
) -> Result<UsageSeries, UsageQueueError> {
    let today = parse_today(today)?;
    let merged = aggregate_fleet_usage(environments, None, 0);
    let whole = metric.of(merged.totals.total_tokens, merged.totals.cost_usd);
    let hourly = range == UsageRange::Day1
        && (merged.daily.is_empty() || hours_cover_days(&merged.hourly, &merged.daily));
    let buckets = if hourly {
        hour_buckets(&merged.hourly)
    } else {
        day_buckets(&merged.daily, range, today)
    };
    let columns: Vec<UsageChartColumn> = buckets.iter().map(|b| b.column(metric)).collect();
    let peak = columns.iter().map(|c| c.total).fold(0.0, f64::max);
    Ok(UsageSeries {
        providers: shares(
            merged.providers,
            metric,
            whole,
            |p| (p.total_tokens, Some(p.cost_usd)),
            |a, b| a.provider.display_rank().cmp(&b.provider.display_rank()),
        ),
        models: shares(
            merged.models,
            metric,
            whole,
            |m| (m.total_tokens, m.cost_usd),
            |a, b| a.model.cmp(&b.model),
        ),
        active_day_count: merged.daily.iter().filter(|b| b.total_tokens > 0).count(),
        active_hour_count: merged.hourly.iter().filter(|b| b.total_tokens > 0).count(),
        hourly,
        bands: stacked_bands(&columns),
        scale_max: nice_max(peak),
        columns,
        heatmap: heatmap(&merged.daily, range, metric, today),
        totals: merged.totals,
    })
}

/// Largest first in the metric, then in the other one. An unknown price sorts below a price of zero.
fn shares<T>(
    rows: Vec<T>,
    metric: UsageMetric,
    whole: f64,
    amount: impl Fn(&T) -> (i64, Option<f64>),
    tie: impl Fn(&T, &T) -> std::cmp::Ordering,
) -> Vec<UsageShare<T>> {
    let ranks = |row: &T| {
        let (tokens, cost) = amount(row);
        let (tokens, cost) = (tokens as f64, cost.unwrap_or(-1.0));
        match metric {
            UsageMetric::Tokens => (tokens, cost),
            UsageMetric::Cost => (cost, tokens),
        }
    };
    let mut rows: Vec<T> = rows
        .into_iter()
        .filter(|row| {
            let (tokens, cost) = amount(row);
            tokens > 0 || cost.is_some_and(|cost| cost > 0.0)
        })
        .collect();
    rows.sort_by(|a, b| {
        let (left, right) = (ranks(a), ranks(b));
        right
            .0
            .total_cmp(&left.0)
            .then(right.1.total_cmp(&left.1))
            .then_with(|| tie(a, b))
    });
    rows.into_iter()
        .map(|row| {
            let value = ranks(&row).0.max(0.0);
            let share = if whole > 0.0 {
                (value / whole).clamp(0.0, 1.0)
            } else {
                0.0
            };
            UsageShare { row, share }
        })
        .collect()
}

struct ColumnBucket {
    start_key: String,
    end_key: Option<String>,
    sum: UsageBucket,
}

impl ColumnBucket {
    fn new(start_key: String) -> Self {
        Self {
            sum: UsageBucket::empty(&start_key),
            start_key,
            end_key: None,
        }
    }

    fn column(&self, metric: UsageMetric) -> UsageChartColumn {
        UsageChartColumn {
            key: self.end_key.as_ref().map_or_else(
                || self.start_key.clone(),
                |end| format!("{}..{end}", self.start_key),
            ),
            start_key: self.start_key.clone(),
            end_key: self.end_key.clone(),
            total: metric.of(self.sum.total_tokens, self.sum.cost_usd),
            segments: self
                .sum
                .by_provider
                .iter()
                .map(|p| UsageChartSegment {
                    provider: p.provider,
                    value: metric.of(p.total_tokens, p.cost_usd),
                })
                .filter(|segment| segment.value > 0.0)
                .collect(),
        }
    }
}

/// A host that only counts days would leave an hourly chart with a part of the usage.
fn hours_cover_days(hourly: &[UsageBucket], daily: &[UsageBucket]) -> bool {
    let sum = |rows: &[UsageBucket]| {
        rows.iter().fold((0_i64, 0.0_f64), |(tokens, cost), row| {
            (tokens.saturating_add(row.total_tokens), cost + row.cost_usd)
        })
    };
    let (hours, days) = (sum(hourly), sum(daily));
    !hourly.is_empty() && hours.0 >= days.0 && hours.1 + 1e-9 >= days.1
}

/// The 24 hours of a day. A host names hours (`2026-12-31T10`) in its own time zone without saying which, so
/// computers in other zones add up by the hour on their clock.
fn hour_buckets(hourly: &[UsageBucket]) -> Vec<ColumnBucket> {
    let mut columns: Vec<ColumnBucket> = (0..24)
        .map(|hour| ColumnBucket::new(format!("{hour:02}")))
        .collect();
    for bucket in hourly {
        let hour = bucket
            .key
            .split_once('T')
            .and_then(|(_, time)| time.get(..2)?.parse::<usize>().ok());
        if let Some(column) = hour.and_then(|hour| columns.get_mut(hour)) {
            add_bucket(&mut column.sum, bucket);
        }
    }
    columns
}

/// All starts at the first day with usage and has at least 30 days. Long histories add up equal groups of
/// days, and the newest group ends today.
fn day_buckets(daily: &[UsageBucket], range: UsageRange, today: i64) -> Vec<ColumnBucket> {
    let since = match range {
        UsageRange::Day1 => today,
        UsageRange::Days7 => today - 6,
        UsageRange::Days30 => today - 29,
        UsageRange::All => {
            let latest = today - (ALL_MIN_COLUMNS - 1);
            let earliest = parse_ymd_to_epoch_days(USAGE_ALL_TIME_SINCE_DAY).unwrap_or(latest);
            daily
                .iter()
                .filter(|b| b.total_tokens > 0 || b.cost_usd > 0.0)
                .filter_map(|b| parse_ymd_to_epoch_days(&b.key))
                .min()
                .map_or(latest, |first| first.clamp(earliest, latest))
        }
    };
    let mut days: Vec<ColumnBucket> = (since..=today)
        .map(|day| ColumnBucket::new(day_key(day)))
        .collect();
    for bucket in daily {
        let place =
            parse_ymd_to_epoch_days(&bucket.key).and_then(|day| usize::try_from(day - since).ok());
        if let Some(column) = place.and_then(|place| days.get_mut(place)) {
            add_bucket(&mut column.sum, bucket);
        }
    }
    if days.len() <= MAX_COLUMNS {
        return days;
    }
    let mut groups: Vec<ColumnBucket> = days
        .rchunks(days.len().div_ceil(MAX_COLUMNS))
        .filter_map(|group| {
            let mut column = ColumnBucket::new(group.first()?.start_key.clone());
            column.end_key = (group.len() > 1).then(|| group[group.len() - 1].start_key.clone());
            for day in group {
                add_bucket(&mut column.sum, &day.sum);
            }
            Some(column)
        })
        .collect();
    groups.reverse();
    groups
}

fn stacked_bands(columns: &[UsageChartColumn]) -> Vec<UsageChartBand> {
    let mut tops = vec![0.0; columns.len()];
    UsageProviderKind::DISPLAY_ORDER
        .into_iter()
        .filter(|provider| {
            columns
                .iter()
                .any(|c| c.segments.iter().any(|s| s.provider == *provider))
        })
        .map(|provider| UsageChartBand {
            provider,
            points: columns
                .iter()
                .zip(&mut tops)
                .map(|(column, top)| {
                    let bottom = *top;
                    let segment = column.segments.iter().find(|s| s.provider == provider);
                    *top += segment.map_or(0.0, |s| s.value);
                    (bottom, *top)
                })
                .collect(),
        })
        .collect()
}

/// Twice a step of 1, 2, 5 or 10 times a power of ten, so the top and the middle line have short labels.
fn nice_max(peak: f64) -> f64 {
    if !peak.is_finite() || peak <= 0.0 {
        return 0.0;
    }
    let raw_step = peak / 2.0;
    let magnitude = 10_f64.powf(raw_step.log10().floor());
    let step = match raw_step / magnitude {
        n if n > 5.0 => 10.0,
        n if n > 2.0 => 5.0,
        n if n > 1.0 => 2.0,
        _ => 1.0,
    } * magnitude;
    ((peak / step).ceil() * step).max(peak)
}

fn heatmap(
    daily: &[UsageBucket],
    range: UsageRange,
    metric: UsageMetric,
    today: i64,
) -> Option<UsageHeatmap> {
    let by_day: std::collections::BTreeMap<i64, &UsageBucket> = daily
        .iter()
        .filter_map(|b| Some((parse_ymd_to_epoch_days(&b.key)?, b)))
        .collect();
    let end = by_day
        .keys()
        .next_back()
        .map_or(today, |last| today.max(*last));
    let start = match range {
        UsageRange::Day1 | UsageRange::Days7 => return None,
        UsageRange::Days30 => end - 29,
        UsageRange::All => {
            let first = by_day.keys().next().copied().unwrap_or(end);
            first
                .min(end - (HEATMAP_MIN_ALL_WEEKS * 7 - 1))
                .max(end - (HEATMAP_MAX_WEEKS * 7 - 7))
        }
    };
    let value = |day: i64| {
        by_day
            .get(&day)
            .map_or(0.0, |b| metric.of(b.total_tokens, b.cost_usd))
    };
    let mut active: Vec<f64> = (start..=end).map(value).filter(|v| *v > 0.0).collect();
    active.sort_by(f64::total_cmp);
    // By rank, so one heavy day does not fade all the others.
    let grade = |value: f64| {
        let at_or_below = active.partition_point(|v| *v <= value);
        match at_or_below as f64 / active.len().max(1) as f64 {
            _ if value <= 0.0 => 0,
            share if share <= 0.25 => 1,
            share if share <= 0.5 => 2,
            share if share <= 0.75 => 3,
            _ => 4,
        }
    };

    let grid_start = start - weekday(start);
    let grid_end = end + 6 - weekday(end);
    let days: Vec<UsageHeatmapDay> = (grid_start..=grid_end)
        .map(|day| {
            let in_range = (start..=end).contains(&day);
            let bucket = by_day.get(&day).filter(|_| in_range);
            UsageHeatmapDay {
                date: day_key(day),
                total_tokens: bucket.map_or(0, |b| b.total_tokens),
                cost_usd: bucket.map_or(0.0, |b| b.cost_usd),
                sessions: bucket.map_or(0, |b| b.sessions),
                grade: if in_range { grade(value(day)) } else { 0 },
                in_range,
            }
        })
        .collect();

    // A name sits on the week of the first shown day of its month. Names closer than three weeks would overlap.
    let mut months: Vec<UsageHeatmapMonth> = Vec::new();
    for day in start..=end {
        let date = epoch_ms_to_utc_components(day * MS_PER_DAY);
        if day != start && date.day != 1 {
            continue;
        }
        let next = UsageHeatmapMonth {
            month: date.month,
            year: date.year,
            week: (day - grid_start) / 7,
        };
        match months.last() {
            Some(last) if next.week - last.week < HEATMAP_MONTH_SPACING => {
                if months.len() == 1 && last.week == 0 {
                    months[0] = next;
                }
            }
            _ => months.push(next),
        }
    }
    Some(UsageHeatmap {
        active_days: days
            .iter()
            .filter(|d| d.total_tokens > 0 || d.cost_usd > 0.0)
            .count(),
        weeks: (grid_end - grid_start + 1) / 7,
        days,
        months,
    })
}

/// 0 is Sunday. Day 0 of the epoch was a Thursday.
fn weekday(day: i64) -> i64 {
    (day + 4).rem_euclid(7)
}

fn day_key(day: i64) -> String {
    let date = epoch_ms_to_utc_components(day * MS_PER_DAY);
    format!("{:04}-{:02}-{:02}", date.year, date.month, date.day)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bucket(key: &str, tokens: i64, cost: f64) -> UsageBucket {
        UsageBucket {
            by_provider: vec![UsageProviderAmount {
                provider: UsageProviderKind::Codex,
                total_tokens: tokens,
                cost_usd: cost,
                sessions: 1,
            }],
            total_tokens: tokens,
            cost_usd: cost,
            sessions: 1,
            ..UsageBucket::empty(key)
        }
    }

    fn computer(daily: Vec<UsageBucket>, hourly: Vec<UsageBucket>) -> UsageEnvironmentSummary {
        UsageEnvironmentSummary {
            daily,
            hourly,
            ..Default::default()
        }
    }

    const TODAY: &str = "2026-12-31";

    fn series(
        env: &UsageEnvironmentSummary,
        range: UsageRange,
        metric: UsageMetric,
    ) -> UsageSeries {
        project_usage_series(std::slice::from_ref(env), range, metric, TODAY).unwrap()
    }

    #[test]
    fn a_range_ends_today() {
        let days = |range, today| usage_range_days(range, today).unwrap();
        let pair = |a: &str, b: &str| (a.to_owned(), b.to_owned());
        assert_eq!(days(UsageRange::Day1, TODAY), pair(TODAY, TODAY));
        assert_eq!(
            days(UsageRange::Days7, "2026-03-10"),
            pair("2026-03-04", "2026-03-10")
        );
        assert_eq!(days(UsageRange::Days30, TODAY), pair("2026-12-02", TODAY));
        assert_eq!(days(UsageRange::All, TODAY), pair("2000-01-01", TODAY));
        assert!(usage_range_days(UsageRange::Day1, "31.12.").is_err());
    }

    #[test]
    fn hours_add_up_by_the_clock_of_each_computer() {
        let env = computer(
            vec![],
            [
                "2026-12-31T10",
                "2026-12-30T10",
                "2026-12-31T23:00:00.000Z",
                "2026-12-31T24",
                "noon",
            ]
            .map(|key| bucket(key, 10, 1.0))
            .to_vec(),
        );
        let day = series(&env, UsageRange::Day1, UsageMetric::Tokens);
        assert!(day.hourly);
        assert_eq!(day.columns.len(), 24);
        let used: Vec<_> = day.columns.iter().filter(|c| c.total > 0.0).collect();
        assert_eq!(
            used.iter().map(|c| c.total).collect::<Vec<_>>(),
            [20.0, 10.0]
        );
        assert_eq!(
            used.iter().map(|c| c.key.as_str()).collect::<Vec<_>>(),
            ["10", "23"]
        );
    }

    #[test]
    fn a_day_shows_hours_only_when_they_hold_all_of_it() {
        let hourly = |hours: i64| {
            let env = computer(
                vec![bucket("2026-12-31", 10, 1.0)],
                vec![bucket("2026-12-31T09:00:00Z", hours, 1.0)],
            );
            series(&env, UsageRange::Day1, UsageMetric::Tokens)
        };
        assert!(hourly(10).hourly);
        let days = hourly(9);
        assert!(!days.hourly);
        assert_eq!(days.columns.len(), 1);
    }

    #[test]
    fn all_drops_idle_days_and_groups_from_the_newest() {
        let columns = |first: &str| {
            let rows = vec![bucket(first, 5, 1.0), bucket("2026-12-31", 7, 1.0)];
            series(
                &computer(rows, vec![]),
                UsageRange::All,
                UsageMetric::Tokens,
            )
            .columns
        };
        assert_eq!(columns("2026-12-30").len(), 30);
        assert_eq!(columns("2026-10-01")[0].key, "2026-10-01");
        let long = columns("2026-08-01"); // 153 days in groups of two
        assert_eq!(long.len(), 77);
        assert_eq!(
            (long[0].key.as_str(), long[0].end_key.as_ref()),
            ("2026-08-01", None)
        );
        assert_eq!(long[76].key, "2026-12-30..2026-12-31");
        assert_eq!((long[0].total, long[76].total), (5.0, 7.0));
    }

    #[test]
    fn rows_bands_and_unknown_prices() {
        let row = |provider: UsageProviderKind, tokens, cost| UsageModelRow {
            id: provider.id().to_owned(),
            provider,
            model: provider.id().to_owned(),
            total_tokens: tokens,
            cost_usd: cost,
        };
        let mut day = bucket("2026-12-31", 40, 3.0);
        day.by_provider.insert(
            0,
            UsageProviderAmount {
                provider: UsageProviderKind::Claude,
                total_tokens: 60,
                cost_usd: 1.0,
                sessions: 1,
            },
        );
        day.total_tokens = 110; // 10 of a provider the apps do not know
        let env = UsageEnvironmentSummary {
            totals: UsageTotals {
                total_tokens: 110,
                cost_usd: 4.0,
                ..Default::default()
            },
            providers: day.by_provider.clone(),
            models: vec![
                row(UsageProviderKind::Pi, 90, None),
                row(UsageProviderKind::Codex, 20, Some(4.0)),
            ],
            ..computer(vec![day], vec![])
        };
        let both = |metric| {
            project_usage_series(
                &[env.clone(), Default::default()],
                UsageRange::Days7,
                metric,
                TODAY,
            )
            .unwrap()
        };
        let tokens = both(UsageMetric::Tokens);
        assert_eq!(tokens.providers[0].row.provider, UsageProviderKind::Claude);
        assert_eq!(tokens.models[0].row.cost_usd, None);
        assert_eq!(tokens.columns[6].total, 110.0);
        assert_eq!(tokens.scale_max, 200.0);
        let tops: Vec<_> = tokens
            .bands
            .iter()
            .map(|b| (b.provider, b.points[6]))
            .collect();
        assert_eq!(
            tops,
            [
                (UsageProviderKind::Codex, (0.0, 40.0)),
                (UsageProviderKind::Claude, (40.0, 100.0))
            ]
        );
        let cost = both(UsageMetric::Cost);
        assert_eq!(
            (cost.providers[0].row.provider, cost.providers[0].share),
            (UsageProviderKind::Codex, 0.75)
        );
        assert_eq!(
            (cost.models[1].row.cost_usd, cost.models[1].share),
            (None, 0.0)
        );
    }

    #[test]
    fn the_calendar_has_whole_weeks_and_grades_by_rank() {
        let rows = [
            ("2026-12-28", 1),
            ("2026-12-29", 2),
            ("2026-12-30", 3),
            ("2026-12-31", 4_000),
        ];
        let env = computer(
            rows.map(|(day, tokens)| bucket(day, tokens, 0.0)).to_vec(),
            vec![],
        );
        let calendar = |range| series(&env, range, UsageMetric::Tokens).heatmap;
        let month = calendar(UsageRange::Days30).unwrap();
        assert_eq!(
            (month.weeks, month.days.len(), month.active_days),
            (5, 35, 4)
        );
        assert_eq!(month.days[0].date, "2026-11-29");
        assert!(!month.days[0].in_range && month.days[3].in_range && !month.days[34].in_range);
        let grades: Vec<_> = month.days[29..33].iter().map(|d| d.grade).collect();
        assert_eq!(grades, [1, 2, 3, 4]);
        assert_eq!(
            month.months,
            [UsageHeatmapMonth {
                month: 12,
                year: 2026,
                week: 0
            }]
        );

        let all = calendar(UsageRange::All).unwrap();
        assert_eq!((all.weeks, all.days.len()), (54, 378));
        assert_eq!(all.months.first().map(|m| (m.month, m.week)), Some((1, 1)));
        assert!(
            all.months
                .windows(2)
                .all(|m| m[1].week - m[0].week >= HEATMAP_MONTH_SPACING)
        );
        assert!(calendar(UsageRange::Days7).is_none());
    }
}
