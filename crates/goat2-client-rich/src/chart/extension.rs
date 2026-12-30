//! The `kpi` and `table` kinds, which only the iOS app draws. Values keep their type, because the app formats numbers and
//! translates yes and no.

use super::normalize::{clamp_string, get_own, is_banned_key, read_finite_number};
use super::{ChartParseError, ChartType, MAX_LABEL_CHARS, MAX_TABLE_COLUMNS, NormalizedChartSpec};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

const MAX_KPI_ITEMS: usize = 12;
const MAX_TABLE_ROWS: usize = 100;
const MAX_UNIT_CHARS: usize = 16;
const MAX_DELTA_CHARS: usize = 24;

type Object = Map<String, Value>;

/// Whether a metric got better or worse.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KpiTrend {
    Up,
    Down,
    Neutral,
}

/// One metric. It has a `value` to format with `unit` and `format`, or a `text` to show as it is.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KpiItem {
    pub label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub format: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub delta: Option<String>,
    pub trend: KpiTrend,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subtitle: Option<String>,
}

/// Columns and rows of a `table` chart. A cell is null, a boolean, a number or a string.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChartTable {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<Value>>,
}

pub(super) fn extension_kind(obj: &Object) -> Option<ChartType> {
    let kind = first(obj, &["kind", "type", "chartType"])?.as_str()?;
    match kind.trim().to_ascii_lowercase().as_str() {
        "kpi" | "metric" | "stat" | "stats" => Some(ChartType::Kpi),
        "table" => Some(ChartType::Table),
        _ => None,
    }
}

/// Fills the items or the table of a spec that already has its title, unit and format.
pub(super) fn normalize_extension(
    obj: &Object,
    spec: &mut NormalizedChartSpec,
) -> Result<(), ChartParseError> {
    if spec.chart_type == ChartType::Kpi {
        spec.kpi_items = kpi_items(obj, spec);
        if spec.kpi_items.is_empty() {
            return Err(ChartParseError::new("KPI chart contains no valid metrics"));
        }
    } else {
        let table = table(obj);
        if table.columns.is_empty() || table.rows.is_empty() {
            return Err(ChartParseError::new("Table chart has no rows or columns"));
        }
        spec.table = Some(table);
    }
    Ok(())
}

fn first<'a>(obj: &'a Object, keys: &[&str]) -> Option<&'a Value> {
    keys.iter().find_map(|key| get_own(obj, key))
}

fn kpi_items(obj: &Object, spec: &NormalizedChartSpec) -> Vec<KpiItem> {
    let metric = |index: usize| format!("Metric {}", index + 1);
    if let Some(items) = first(obj, &["items", "metrics", "kpis", "data"]).and_then(Value::as_array)
    {
        return items
            .iter()
            .take(MAX_KPI_ITEMS)
            .enumerate()
            .filter_map(|(index, item)| {
                let item = item.as_object()?;
                let value = read_finite_number(get_own(item, "value"));
                let text = clamp_string(first(item, &["value", "formattedValue"]), MAX_LABEL_CHARS)
                    .filter(|_| value.is_none());
                if value.is_none() && text.is_none() {
                    return None;
                }
                let delta = clamp_string(first(item, &["delta", "change"]), MAX_DELTA_CHARS);
                Some(KpiItem {
                    label: clamp_string(first(item, &["label", "title", "name"]), MAX_LABEL_CHARS)
                        .unwrap_or_else(|| metric(index)),
                    value,
                    text,
                    unit: clamp_string(get_own(item, "unit"), MAX_UNIT_CHARS)
                        .or_else(|| spec.unit.clone()),
                    format: clamp_string(get_own(item, "format"), MAX_DELTA_CHARS)
                        .or_else(|| spec.format.clone()),
                    trend: trend(get_own(item, "trend"), delta.as_deref()),
                    delta,
                    subtitle: clamp_string(first(item, &["subtitle", "caption"]), MAX_LABEL_CHARS),
                })
            })
            .collect();
    }

    let plain = |label: String, value: f64| KpiItem {
        label,
        value: Some(value),
        text: None,
        unit: spec.unit.clone(),
        format: spec.format.clone(),
        delta: None,
        trend: KpiTrend::Neutral,
        subtitle: None,
    };
    if let Some(value) = read_finite_number(get_own(obj, "value")) {
        let label = clamp_string(get_own(obj, "label"), MAX_LABEL_CHARS)
            .or_else(|| spec.title.clone())
            .unwrap_or_else(|| "Value".to_owned());
        let delta = clamp_string(first(obj, &["delta", "change"]), MAX_DELTA_CHARS);
        return vec![KpiItem {
            trend: trend(get_own(obj, "trend"), delta.as_deref()),
            delta,
            subtitle: spec.subtitle.clone(),
            ..plain(label, value)
        }];
    }

    let labels = get_own(obj, "labels").and_then(Value::as_array);
    let values = get_own(obj, "values")
        .and_then(Value::as_array)
        .or_else(|| {
            let series = get_own(obj, "series")?.as_array()?.first()?.as_object()?;
            get_own(series, "values")?.as_array()
        });
    let (Some(labels), Some(values)) = (labels, values) else {
        return Vec::new();
    };
    labels
        .iter()
        .zip(values)
        .take(MAX_KPI_ITEMS)
        .enumerate()
        .filter_map(|(index, (label, value))| {
            let label = clamp_string(Some(label), MAX_LABEL_CHARS).unwrap_or_else(|| metric(index));
            Some(plain(label, read_finite_number(Some(value))?))
        })
        .collect()
}

fn trend(raw: Option<&Value>, delta: Option<&str>) -> KpiTrend {
    match raw.and_then(Value::as_str) {
        Some(word) => match word.trim().to_ascii_lowercase().as_str() {
            "up" | "positive" | "good" => KpiTrend::Up,
            "down" | "negative" | "bad" => KpiTrend::Down,
            _ => KpiTrend::Neutral,
        },
        None if delta.is_some_and(|d| d.starts_with('+')) => KpiTrend::Up,
        None if delta.is_some_and(|d| d.starts_with('-')) => KpiTrend::Down,
        None => KpiTrend::Neutral,
    }
}

fn table(obj: &Object) -> ChartTable {
    let column = |index: usize| format!("Col {}", index + 1);
    let mut columns: Vec<String> = get_own(obj, "columns")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .take(MAX_TABLE_COLUMNS)
        .enumerate()
        .map(|(index, name)| {
            clamp_string(Some(name), MAX_LABEL_CHARS).unwrap_or_else(|| column(index))
        })
        .collect();

    let array = |key: &str| get_own(obj, key).and_then(Value::as_array);
    let raw_rows: Vec<&Vec<Value>> = array("rows")
        .into_iter()
        .flatten()
        .filter_map(Value::as_array)
        .take(MAX_TABLE_ROWS)
        .collect();
    if let Some(head) = raw_rows.first() {
        if columns.is_empty() {
            columns = (0..head.len().min(MAX_TABLE_COLUMNS)).map(column).collect();
        }
        let rows = raw_rows
            .iter()
            .map(|row| {
                row.iter()
                    .take(MAX_TABLE_COLUMNS)
                    .map(|v| cell(Some(v)))
                    .collect()
            })
            .collect();
        return ChartTable { columns, rows };
    }

    let records: Vec<&Object> = array("data")
        .into_iter()
        .flatten()
        .filter_map(Value::as_object)
        .take(MAX_TABLE_ROWS)
        .collect();
    if let Some(head) = records.first()
        && columns.is_empty()
    {
        // A workspace build keeps the order of the document, the apps get sorted keys.
        columns = head
            .keys()
            .filter(|key| !is_banned_key(key))
            .cloned()
            .collect();
        columns.sort_unstable();
        columns.truncate(MAX_TABLE_COLUMNS);
    }
    let rows = records
        .iter()
        .map(|record| {
            columns
                .iter()
                .map(|key| cell(get_own(record, key)))
                .collect()
        })
        .collect();
    ChartTable { columns, rows }
}

fn cell(value: Option<&Value>) -> Value {
    if let Some(Value::Bool(flag)) = value {
        return Value::Bool(*flag);
    }
    read_finite_number(value)
        .map(Value::from)
        .or_else(|| clamp_string(value, MAX_LABEL_CHARS).map(Value::String))
        .unwrap_or(Value::Null)
}
