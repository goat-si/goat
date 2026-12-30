//! Canonical `chart-json` validator, streaming partial-JSON repairer, and normalized
//! series/axis projection (`packages/shared/src/chartJson.ts` parity).

mod extension;
mod normalize;
mod repair;

pub use extension::{ChartTable, KpiItem, KpiTrend};
pub use repair::try_repair_partial_json;

use normalize::normalize_chart_value;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;

pub const CHART_JSON_MAX_BYTES: usize = 64 * 1024;
pub const MAX_SERIES: usize = 12;
pub const MAX_POINTS: usize = 500;
pub const MAX_TOTAL_PRIMITIVES: usize = 2_400;
pub const MAX_PIE_SLICES: usize = 24;
pub const MAX_TITLE_CHARS: usize = 120;
pub const MAX_LABEL_CHARS: usize = 48;
pub const MAX_TABLE_COLUMNS: usize = 12;
pub const MAX_REPRESENTABLE_MAGNITUDE: f64 = 1e150;

/// Supported canonical `chart-json` visual types.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ChartType {
    Bar,
    GroupedBar,
    StackedBar,
    Line,
    Area,
    Pie,
    Donut,
    Scatter,
    Kpi,
    Table,
}

/// Bar chart axis orientation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChartOrientation {
    Vertical,
    Horizontal,
}

/// Normalized scatter coordinate point.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NormalizedChartPoint {
    pub x: f64,
    pub y: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

/// Normalized data series ready for native Canvas / SwiftUI / Compose rendering.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NormalizedChartSeries {
    pub name: String,
    pub values: Vec<Option<f64>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub points: Option<Vec<NormalizedChartPoint>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    pub color_index: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value_prefix: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value_suffix: Option<String>,
}

/// Computed axis bounds and nice-number ticks.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AxisRange {
    pub min: f64,
    pub max: f64,
    pub ticks: Vec<f64>,
}

/// Normalized, bounds-checked `chart-json` specification.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NormalizedChartSpec {
    pub chart_type: ChartType,
    pub orientation: ChartOrientation,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subtitle: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub footer: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    /// `percent`, `usd` and the like, for a chart without a `unit`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub format: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub x_label: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub y_label: Option<String>,
    pub show_values: bool,
    pub show_legend: bool,
    pub labels: Vec<String>,
    pub series: Vec<NormalizedChartSeries>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub kpi_items: Vec<KpiItem>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub table: Option<ChartTable>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub y_axis: Option<AxisRange>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub x_axis: Option<AxisRange>,
}

/// Successful parse & normalization output.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChartParseResult {
    pub spec: NormalizedChartSpec,
    pub repaired: bool,
}

/// Parse/validation failure with safe fallback reason.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("{reason}")]
pub struct ChartParseError {
    pub reason: String,
}

impl ChartParseError {
    pub(crate) fn new(reason: impl Into<String>) -> Self {
        Self {
            reason: reason.into(),
        }
    }
}

/// Parses, bounds-checks, and normalizes a `chart-json` payload with axis projection.
pub fn parse_chart_json(raw: &str, streaming: bool) -> Result<ChartParseResult, ChartParseError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(ChartParseError::new("Empty chart-json block"));
    }
    if trimmed.len() > CHART_JSON_MAX_BYTES {
        return Err(ChartParseError::new(format!(
            "Chart JSON exceeds {CHART_JSON_MAX_BYTES} byte limit"
        )));
    }

    if let Ok(value) = serde_json::from_str::<Value>(trimmed) {
        let spec = normalize_chart_value(&value)?;
        return Ok(ChartParseResult {
            spec,
            repaired: false,
        });
    }

    if streaming
        && let Some(repaired) = try_repair_partial_json(trimmed)
        && let Ok(value) = serde_json::from_str::<Value>(&repaired)
    {
        let spec = normalize_chart_value(&value)?;
        return Ok(ChartParseResult {
            spec,
            repaired: true,
        });
    }

    Err(ChartParseError::new("Invalid chart-json syntax"))
}

/// Computes a nice-number axis range `[min, max]` and ticks suitable for native Canvas axes.
pub fn compute_nice_axis_range(min_val: f64, max_val: f64, include_zero: bool) -> AxisRange {
    if !min_val.is_finite()
        || !max_val.is_finite()
        || min_val.abs() > MAX_REPRESENTABLE_MAGNITUDE
        || max_val.abs() > MAX_REPRESENTABLE_MAGNITUDE
    {
        return AxisRange {
            min: 0.0,
            max: 1.0,
            ticks: vec![0.0, 1.0],
        };
    }

    let (raw_lo, raw_hi) = if min_val <= max_val {
        (min_val, max_val)
    } else {
        (max_val, min_val)
    };

    let mut lo = if include_zero {
        raw_lo.min(0.0)
    } else {
        raw_lo
    };
    let mut hi = if include_zero {
        raw_hi.max(0.0)
    } else {
        raw_hi
    };

    if !(hi - lo).is_finite() {
        return AxisRange {
            min: 0.0,
            max: 1.0,
            ticks: vec![0.0, 1.0],
        };
    }

    if (hi - lo).abs() < f64::EPSILON {
        if hi == 0.0 {
            hi = 1.0;
        } else if hi > 0.0 {
            lo = 0.0;
            hi = (hi * 1.2).min(MAX_REPRESENTABLE_MAGNITUDE);
        } else {
            lo = (lo * 1.2).max(-MAX_REPRESENTABLE_MAGNITUDE);
            hi = 0.0;
        }
    }

    let target_ticks = 5.0;
    let range = nice_number(hi - lo, false);
    let step = nice_number(range / (target_ticks - 1.0), true).max(f64::EPSILON);
    let nice_min = (lo / step).floor() * step;
    let nice_max = (hi / step).ceil() * step;

    let mut ticks = Vec::new();
    let mut current = nice_min;
    let limit = nice_max + step * 0.5;
    while current <= limit && ticks.len() < 12 {
        let cleaned = if current.abs() < step * 1e-9 {
            0.0
        } else {
            current
        };
        ticks.push(cleaned);
        current += step;
    }

    AxisRange {
        min: if nice_min.abs() < step * 1e-9 {
            0.0
        } else {
            nice_min
        },
        max: nice_max,
        ticks,
    }
}

/// Compact tabular-friendly value formatter matching `@goat2/shared/chartJson` `formatChartValue`.
pub fn format_chart_value(
    value: f64,
    unit: Option<&str>,
    prefix: Option<&str>,
    suffix: Option<&str>,
) -> String {
    if !value.is_finite() {
        return "—".to_owned();
    }

    let abs_val = value.abs();
    let num_str = if abs_val >= 1e15 {
        format!("{value:.2e}")
    } else if abs_val >= 1_000_000_000.0 {
        format!("{}B", trim_decimal(value / 1_000_000_000.0, 2))
    } else if abs_val >= 1_000_000.0 {
        format!("{}M", trim_decimal(value / 1_000_000.0, 2))
    } else if abs_val >= 10_000.0 {
        format!("{}K", trim_decimal(value / 1_000.0, 1))
    } else if value.fract() == 0.0 && abs_val < 1_000_000_000.0 {
        format_integer_with_commas(value.round() as i64)
    } else if abs_val >= 100.0 {
        trim_decimal(value, 1)
    } else if abs_val >= 1.0 {
        trim_decimal(value, 2)
    } else {
        trim_decimal(value, 3)
    };

    let p = prefix.unwrap_or("");
    let s = suffix.unwrap_or("");
    if !p.is_empty() || !s.is_empty() {
        return format!("{p}{num_str}{s}");
    }

    let Some(unit) = unit.map(str::trim).filter(|u| !u.is_empty()) else {
        return num_str;
    };

    if matches!(unit, "%" | "°" | "°C" | "°F" | "K") {
        return format!("{num_str}{unit}");
    }
    if matches!(unit, "$" | "€" | "£" | "¥" | "₩") {
        if value < 0.0 && num_str != "0" {
            let unsigned = num_str.strip_prefix('-').unwrap_or(&num_str);
            return format!("-{unit}{unsigned}");
        }
        return format!("{unit}{num_str}");
    }
    format!("{num_str} {unit}")
}

fn nice_number(range: f64, round: bool) -> f64 {
    if !range.is_finite() || range <= 0.0 {
        return 1.0;
    }
    let exp = range.log10().floor();
    let frac = range / 10_f64.powf(exp);
    let nice_frac = if round {
        if frac < 1.5 {
            1.0
        } else if frac < 3.0 {
            2.0
        } else if frac < 7.0 {
            5.0
        } else {
            10.0
        }
    } else if frac <= 1.0 {
        1.0
    } else if frac <= 2.0 {
        2.0
    } else if frac <= 5.0 {
        5.0
    } else {
        10.0
    };
    nice_frac * 10_f64.powf(exp)
}

fn trim_decimal(value: f64, max_places: usize) -> String {
    let formatted = format!("{value:.max_places$}");
    if !formatted.contains('.') {
        return formatted;
    }
    let trimmed = formatted.trim_end_matches('0').trim_end_matches('.');
    if trimmed == "-0" {
        "0".to_owned()
    } else {
        trimmed.to_owned()
    }
}

fn format_integer_with_commas(value: i64) -> String {
    let negative = value < 0;
    let digits = value.unsigned_abs().to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3 + usize::from(negative));
    if negative {
        out.push('-');
    }
    for (idx, ch) in digits.chars().enumerate() {
        let rem = digits.len() - idx;
        if idx > 0 && rem.is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_bar_line_and_table_data_shapes_with_axis_projection() {
        let raw = r##"{
            "type": "grouped_bar",
            "title": "Latency by Host",
            "unit": "ms",
            "data": [
                {"name": "M1", "p50": 12, "p95": 38},
                {"name": "Linux", "p50": 18, "p95": 44}
            ],
            "series": [
                {"dataKey": "p50", "name": "P50", "color": "#2563eb"},
                {"dataKey": "p95", "name": "P95", "color": "javascript:bad"}
            ]
        }"##;
        let parsed = parse_chart_json(raw, false).unwrap();
        assert!(!parsed.repaired);
        assert_eq!(parsed.spec.chart_type, ChartType::GroupedBar);
        assert_eq!(parsed.spec.labels, vec!["M1", "Linux"]);
        assert_eq!(parsed.spec.series.len(), 2);
        assert_eq!(parsed.spec.series[0].color.as_deref(), Some("#2563eb"));
        assert_eq!(parsed.spec.series[1].color, None);
        assert!(parsed.spec.show_legend);
        let y_axis = parsed.spec.y_axis.as_ref().unwrap();
        assert_eq!(y_axis.min, 0.0);
        assert!(y_axis.max >= 44.0);
        assert!(y_axis.ticks.len() >= 2);
    }

    #[test]
    fn normalizes_scatter_stacked_and_horizontal_bar_orientations() {
        let scatter = r#"{"type":"scatter","data":[{"x":1,"y":10},{"x":5,"y":50}]}"#;
        let parsed = parse_chart_json(scatter, false).unwrap();
        assert_eq!(parsed.spec.chart_type, ChartType::Scatter);
        assert!(parsed.spec.x_axis.is_some());
        assert!(parsed.spec.y_axis.is_some());

        let stacked = r#"{"type":"stacked-bar","layout":"vertical","labels":["Q1"],"series":[{"name":"A","values":[30]},{"name":"B","values":[45]}]}"#;
        let parsed = parse_chart_json(stacked, false).unwrap();
        assert_eq!(parsed.spec.chart_type, ChartType::StackedBar);
        assert_eq!(parsed.spec.orientation, ChartOrientation::Horizontal);
        assert!(parsed.spec.y_axis.as_ref().unwrap().max >= 75.0);
    }

    #[test]
    fn merges_excess_pie_slices_into_other_and_clamps_negatives() {
        let mut slices = Vec::new();
        for i in 0..30 {
            slices.push(serde_json::json!({"label": format!("S{i}"), "value": i as i64 - 2}));
        }
        let raw = serde_json::json!({
            "type": "donut",
            "slices": slices
        })
        .to_string();
        let parsed = parse_chart_json(&raw, false).unwrap();
        assert_eq!(parsed.spec.chart_type, ChartType::Donut);
        assert_eq!(parsed.spec.labels.len(), MAX_PIE_SLICES);
        assert_eq!(parsed.spec.labels.last().map(String::as_str), Some("Other"));
        assert_eq!(parsed.spec.series[0].values[0], Some(0.0));
    }

    #[test]
    fn repairs_streaming_partial_chart_json_and_rejects_oversized_or_empty() {
        let partial =
            r#"{"type":"line","labels":["Jan","Feb"],"series":[{"name":"Rev","values":[10, 25,"#;
        let parsed = parse_chart_json(partial, true).unwrap();
        assert!(parsed.repaired);
        assert_eq!(parsed.spec.chart_type, ChartType::Line);
        assert_eq!(parsed.spec.series[0].values, vec![Some(10.0), Some(25.0)]);

        assert!(parse_chart_json(partial, false).is_err());
        assert!(parse_chart_json(&" ".repeat(CHART_JSON_MAX_BYTES + 1), false).is_err());

        // Streaming repair preserves valid trailing `true` / `false` booleans.
        let partial_bool =
            r#"{"type":"bar","labels":["A"],"values":[10],"showValues":true,"showLegend":false"#;
        let repaired_bool = parse_chart_json(partial_bool, true).unwrap();
        assert!(repaired_bool.repaired);
        assert!(repaired_bool.spec.show_values);
        assert!(!repaired_bool.spec.show_legend);

        // A dangling key, an unfinished exponent and 32 KiB of escaped quotes in an open string or key.
        let quotes = "\\\"".repeat(16_000);
        for tail in [
            r#","subti"#.to_owned(),
            r#","title":"#.to_owned(),
            format!(r#","title":"{quotes}"#),
            format!(r#","{quotes}":"#),
        ] {
            let raw = format!(r#"{{"type":"bar","labels":["A"],"values":[1]{tail}"#);
            assert!(parse_chart_json(&raw, true).unwrap().repaired);
        }
        let exponent =
            parse_chart_json(r#"{"type":"bar","labels":["A"],"values":[10, 1e+"#, true).unwrap();
        assert_eq!(exponent.spec.series[0].values, vec![Some(10.0)]);
    }

    fn chart(raw: &str) -> NormalizedChartSpec {
        parse_chart_json(raw, false).expect(raw).spec
    }

    #[test]
    fn reads_every_kind_alias_and_value_shape_the_apps_accept() {
        for (kind, chart_type) in [
            ("horizontalBar", ChartType::Bar),
            ("groupedBar", ChartType::GroupedBar),
            ("grouped", ChartType::GroupedBar),
            ("stackedColumn", ChartType::StackedBar),
            ("stacked", ChartType::StackedBar),
        ] {
            let spec = chart(&format!(r#"{{"kind":"{kind}","values":[1]}}"#));
            assert_eq!(spec.chart_type, chart_type, "{kind}");
        }

        let points =
            chart(r#"{"type":"area","format":"percent","series":[{"points":[12,true,25]}]}"#);
        assert_eq!(points.series[0].values, vec![Some(12.0), None, Some(25.0)]);
        assert_eq!(points.format.as_deref(), Some("percent"));

        let numbers = chart(r#"{"type":"bar","labels":["Z","O"],"data":[0,1,true]}"#);
        assert_eq!(numbers.series[0].values, vec![Some(0.0), Some(1.0), None]);
        assert_eq!(numbers.labels, ["Z", "O", "#3"]);
        let named =
            chart(r#"{"type":"bar","values":[1,{"label":"Tue","value":2},{"name":"Wed","y":3}]}"#);
        assert_eq!(named.labels, ["#1", "Tue", "Wed"]);
        assert_eq!(
            named.series[0].values,
            vec![Some(1.0), Some(2.0), Some(3.0)]
        );

        let rows = r##"{"type":"bar","color":"#abc","data":[{"day":"Mon","n":4}]}"##;
        assert_eq!(chart(rows).series[0].color.as_deref(), Some("#abc"));
        let keyed = chart(r#"{"type":"line","data":[{"x":"a","n":4}],"series":[{"yKey":"n"}]}"#);
        assert_eq!(keyed.series[0].values, vec![Some(4.0)]);
    }

    #[test]
    fn normalizes_kpi_and_table_kinds() {
        let kpi = chart(
            r#"{"kind":"KPI","format":"usd","items":[
                {"label":"Cost","value":"12.5","change":"-3"},
                {"value":40,"unit":"ms","trend":"good"},
                {"label":"dropped"},
                {"label":"State","value":"steady","format":"percent"}]}"#,
        );
        let [cost, latency, state] = kpi.kpi_items.as_slice() else {
            panic!("{:?}", kpi.kpi_items);
        };
        assert_eq!((cost.value, cost.trend), (Some(12.5), KpiTrend::Down));
        assert_eq!(cost.format.as_deref(), Some("usd"));
        assert_eq!(latency.label, "Metric 2");
        assert_eq!(
            (latency.unit.as_deref(), latency.trend),
            (Some("ms"), KpiTrend::Up)
        );
        assert_eq!((state.value, state.text.as_deref()), (None, Some("steady")));
        assert_eq!(state.format.as_deref(), Some("percent"));

        let single = chart(r#"{"type":"stat","title":"Uptime","value":99,"delta":"+1"}"#);
        assert_eq!(single.kpi_items[0].label, "Uptime");
        assert_eq!(single.kpi_items[0].trend, KpiTrend::Up);
        let pairs = chart(r#"{"type":"metric","labels":["A",1],"series":[{"values":[1,2,3]}]}"#);
        assert_eq!(pairs.kpi_items.len(), 2);

        let table = chart(r#"{"kind":"table","rows":[["a",1,true,null],["b"]]}"#)
            .table
            .unwrap();
        assert_eq!(table.columns, ["Col 1", "Col 2", "Col 3", "Col 4"]);
        assert_eq!(
            serde_json::json!(table.rows),
            serde_json::json!([["a", 1.0, true, null], ["b"]])
        );
        let records =
            chart(r#"{"kind":"table","data":[{"p95":38,"api":"a","__proto__":1},{"p95":"64"}]}"#);
        let records = records.table.unwrap();
        assert_eq!(records.columns, ["api", "p95"]);
        assert_eq!(
            serde_json::json!(records.rows),
            serde_json::json!([["a", 38.0], [null, 64.0]])
        );

        for empty in [
            r#"{"kind":"kpi","items":[{}]}"#,
            r#"{"kind":"table","rows":[[]]}"#,
        ] {
            assert!(parse_chart_json(empty, false).is_err(), "{empty}");
        }
    }
}
