//! Series extraction, pie/donut tail merging, color sanitization, and axis projection
//! for `chart-json` payloads.

use super::extension::{extension_kind, normalize_extension};
use super::{
    AxisRange, ChartOrientation, ChartParseError, ChartType, MAX_LABEL_CHARS, MAX_PIE_SLICES,
    MAX_POINTS, MAX_REPRESENTABLE_MAGNITUDE, MAX_SERIES, MAX_TITLE_CHARS, MAX_TOTAL_PRIMITIVES,
    NormalizedChartPoint, NormalizedChartSeries, NormalizedChartSpec, compute_nice_axis_range,
};
use serde_json::{Map, Value};

const PALETTE_COLOR_COUNT: usize = 6;
const BANNED_KEYS: [&str; 3] = ["__proto__", "constructor", "prototype"];

pub(crate) fn normalize_chart_value(value: &Value) -> Result<NormalizedChartSpec, ChartParseError> {
    let Some(obj) = value.as_object() else {
        return Err(ChartParseError::new("Chart JSON root must be an object"));
    };
    let meta = get_own(obj, "meta").and_then(Value::as_object);
    let (chart_type, orientation) = normalize_chart_type(
        get_own(obj, "type")
            .or_else(|| get_own(obj, "kind"))
            .or_else(|| get_own(obj, "chartType")),
        get_own(obj, "orientation"),
        get_own(obj, "layout"),
        get_own(obj, "horizontal"),
    )
    .or_else(|| Some((extension_kind(obj)?, ChartOrientation::Vertical)))
    .ok_or_else(|| ChartParseError::new("Unsupported or missing chart type"))?;

    let title = clamp_string(
        get_own(obj, "title").or_else(|| meta.and_then(|m| get_own(m, "title"))),
        MAX_TITLE_CHARS,
    );
    let subtitle = clamp_string(
        get_own(obj, "subtitle")
            .or_else(|| get_own(obj, "description"))
            .or_else(|| {
                meta.and_then(|m| get_own(m, "subtitle").or_else(|| get_own(m, "description")))
            }),
        MAX_TITLE_CHARS,
    );
    let footer = clamp_string(
        get_own(obj, "footer").or_else(|| meta.and_then(|m| get_own(m, "footer"))),
        MAX_TITLE_CHARS,
    );
    let unit = clamp_string(
        get_own(obj, "unit")
            .or_else(|| get_own(obj, "valueSuffix"))
            .or_else(|| meta.and_then(|m| get_own(m, "unit"))),
        MAX_LABEL_CHARS,
    );
    let format = clamp_string(
        get_own(obj, "format").or_else(|| meta.and_then(|m| get_own(m, "format"))),
        MAX_LABEL_CHARS,
    );
    let x_label = clamp_string(
        get_own(obj, "xLabel")
            .or_else(|| get_own(obj, "xAxisLabel"))
            .or_else(|| meta.and_then(|m| get_own(m, "xAxisLabel"))),
        MAX_LABEL_CHARS,
    );
    let y_label = clamp_string(
        get_own(obj, "yLabel")
            .or_else(|| get_own(obj, "yAxisLabel"))
            .or_else(|| meta.and_then(|m| get_own(m, "yAxisLabel"))),
        MAX_LABEL_CHARS,
    );

    let show_values = get_own(obj, "showValues").and_then(Value::as_bool) == Some(true);
    let explicit_legend = get_own(obj, "showLegend").and_then(Value::as_bool);

    let mut spec = NormalizedChartSpec {
        chart_type,
        orientation,
        title,
        subtitle,
        footer,
        unit,
        format,
        x_label,
        y_label,
        show_values,
        show_legend: false,
        labels: Vec::new(),
        series: Vec::new(),
        kpi_items: Vec::new(),
        table: None,
        y_axis: None,
        x_axis: None,
    };
    if matches!(chart_type, ChartType::Kpi | ChartType::Table) {
        normalize_extension(obj, &mut spec)?;
        return Ok(spec);
    }
    let (title, y_label) = (spec.title.as_deref(), spec.y_label.as_deref());

    let raw_data: Option<Vec<&Map<String, Value>>> = get_own(obj, "data")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(Value::as_object).collect());
    let raw_series: Option<Vec<&Map<String, Value>>> = get_own(obj, "series")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(Value::as_object).collect());
    let raw_slices: Option<Vec<&Map<String, Value>>> = get_own(obj, "slices")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(Value::as_object).collect());

    let x_key = clamp_string(
        get_own(obj, "xKey")
            .or_else(|| get_own(obj, "nameKey"))
            .or_else(|| get_own(obj, "labelKey")),
        MAX_LABEL_CHARS,
    );
    let value_key = clamp_string(
        get_own(obj, "valueKey").or_else(|| get_own(obj, "yKey")),
        MAX_LABEL_CHARS,
    );

    let mut labels: Vec<String> = get_own(obj, "labels")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .take(MAX_POINTS)
                .enumerate()
                .map(|(i, item)| read_label(Some(item), i))
                .collect()
        })
        .unwrap_or_default();

    let mut series: Vec<NormalizedChartSeries> = Vec::new();

    if chart_type == ChartType::Scatter {
        extract_scatter_series(
            raw_series.as_deref(),
            raw_data.as_deref(),
            x_key.as_deref(),
            value_key.as_deref(),
            y_label.or(title),
            &mut series,
        );
    } else if let Some(rows) = raw_data.as_deref().filter(|r| !r.is_empty()) {
        extract_table_data_series(
            rows,
            raw_series.as_deref(),
            x_key.as_deref(),
            value_key.as_deref(),
            y_label,
            &mut labels,
            &mut series,
        );
        if raw_series.as_deref().is_none_or(<[_]>::is_empty)
            && let Some(only) = series.first_mut()
        {
            only.color = sanitize_hex_color(get_own(obj, "color"));
        }
    } else if let Some(slices) = raw_slices
        .as_deref()
        .filter(|s| !s.is_empty() && matches!(chart_type, ChartType::Pie | ChartType::Donut))
    {
        labels.clear();
        let mut vals = Vec::new();
        for (i, slice) in slices.iter().take(MAX_POINTS).enumerate() {
            let lbl = clamp_string(
                get_own(slice, "label").or_else(|| get_own(slice, "name")),
                MAX_LABEL_CHARS,
            )
            .unwrap_or_else(|| format!("#{}", i + 1));
            labels.push(lbl);
            vals.push(read_finite_number(get_own(slice, "value")));
        }
        series.push(NormalizedChartSeries {
            name: title.unwrap_or("Share").to_owned(),
            values: vals,
            points: None,
            color: None,
            color_index: 0,
            value_prefix: None,
            value_suffix: None,
        });
    } else if let Some(entries) = raw_series.as_deref().filter(|s| !s.is_empty()) {
        let limited = &entries[..entries.len().min(MAX_SERIES)];
        let max_pts = MAX_POINTS.min((MAX_TOTAL_PRIMITIVES / limited.len().max(1)).max(1));
        for (s_idx, entry) in limited.iter().enumerate() {
            let name = clamp_string(
                get_own(entry, "name").or_else(|| get_own(entry, "label")),
                MAX_LABEL_CHARS,
            )
            .unwrap_or_else(|| format!("Series {}", s_idx + 1));
            let vals = get_own(entry, "values")
                .or_else(|| get_own(entry, "data"))
                .or_else(|| get_own(entry, "points"))
                .and_then(Value::as_array)
                .map(|arr| {
                    let raw = &arr[..arr.len().min(max_pts)];
                    read_values(raw, x_key.as_deref(), value_key.as_deref(), &mut labels)
                })
                .unwrap_or_default();
            series.push(NormalizedChartSeries {
                name,
                values: vals,
                points: None,
                color: sanitize_hex_color(get_own(entry, "color")),
                color_index: s_idx % PALETTE_COLOR_COUNT,
                value_prefix: clamp_string(get_own(entry, "valuePrefix"), 16),
                value_suffix: clamp_string(get_own(entry, "valueSuffix"), 16),
            });
        }
        labels.truncate(max_pts);
    } else if let Some(raw_vals) = ["values", "points", "data"]
        .iter()
        .find_map(|key| get_own(obj, key).and_then(Value::as_array))
    {
        let max_pts = raw_vals.len().min(MAX_POINTS);
        let vals = read_values(
            &raw_vals[..max_pts],
            x_key.as_deref(),
            value_key.as_deref(),
            &mut labels,
        );
        series.push(NormalizedChartSeries {
            name: y_label.or(title).unwrap_or("Value").to_owned(),
            values: vals,
            points: None,
            color: sanitize_hex_color(get_own(obj, "color")),
            color_index: 0,
            value_prefix: None,
            value_suffix: None,
        });
        labels.truncate(max_pts);
    }

    if matches!(chart_type, ChartType::Pie | ChartType::Donut) {
        normalize_pie_series(&mut labels, &mut series)?;
    } else if chart_type != ChartType::Scatter {
        let max_len = labels
            .len()
            .max(series.iter().map(|s| s.values.len()).max().unwrap_or(0))
            .min(MAX_POINTS);
        if max_len == 0 || series.is_empty() {
            return Err(ChartParseError::new("Chart has no data series"));
        }
        while labels.len() < max_len {
            labels.push(format!("#{}", labels.len() + 1));
        }
        labels.truncate(max_len);
        for s in &mut series {
            s.values.resize(max_len, None);
        }
    }

    let has_any_value = if chart_type == ChartType::Scatter {
        series
            .iter()
            .any(|s| s.points.as_ref().is_some_and(|pts| !pts.is_empty()))
    } else {
        series.iter().any(|s| s.values.iter().any(Option::is_some))
    };
    if !has_any_value {
        return Err(ChartParseError::new(
            "Chart contains no finite numeric values",
        ));
    }

    let (x_axis, y_axis) = compute_axes(chart_type, &series);
    let default_legend =
        matches!(chart_type, ChartType::Pie | ChartType::Donut) || series.len() > 1;
    spec.show_legend = explicit_legend.unwrap_or(default_legend);
    spec.labels = labels;
    spec.series = series;
    spec.y_axis = y_axis;
    spec.x_axis = x_axis;
    Ok(spec)
}

/// Reads the numbers of one series. An entry can also be an object such as `{"label": "Mon", "value": 3}`, and its label names
/// the point when the chart has no labels of its own.
fn read_values(
    raw: &[Value],
    x_key: Option<&str>,
    value_key: Option<&str>,
    labels: &mut Vec<String>,
) -> Vec<Option<f64>> {
    let name_points = labels.is_empty();
    raw.iter()
        .enumerate()
        .map(|(i, entry)| {
            let Some(point) = entry.as_object() else {
                return read_finite_number(Some(entry));
            };
            if name_points {
                let label = get_own(point, x_key.unwrap_or("label"))
                    .or_else(|| get_own(point, "x"))
                    .or_else(|| get_own(point, "name"));
                labels.extend((labels.len()..i).map(|gap| read_label(None, gap)));
                labels.push(read_label(label, i));
            }
            let value = get_own(point, value_key.unwrap_or("y"));
            read_finite_number(value.or_else(|| get_own(point, "value")))
        })
        .collect()
}

fn read_label(value: Option<&Value>, index: usize) -> String {
    match value {
        Some(Value::Number(n)) => n.as_f64().filter(|v| v.is_finite()).map(|v| v.to_string()),
        other => clamp_string(other, MAX_LABEL_CHARS),
    }
    .unwrap_or_else(|| format!("#{}", index + 1))
}

fn extract_scatter_series(
    raw_series: Option<&[&Map<String, Value>]>,
    raw_data: Option<&[&Map<String, Value>]>,
    x_key: Option<&str>,
    value_key: Option<&str>,
    fallback_name: Option<&str>,
    out: &mut Vec<NormalizedChartSeries>,
) {
    if let Some(entries) = raw_series.filter(|s| !s.is_empty()) {
        let limited = &entries[..entries.len().min(MAX_SERIES)];
        let max_pts = MAX_POINTS.min((MAX_TOTAL_PRIMITIVES / limited.len().max(1)).max(1));
        for (s_idx, entry) in limited.iter().enumerate() {
            let name = clamp_string(
                get_own(entry, "name").or_else(|| get_own(entry, "label")),
                MAX_LABEL_CHARS,
            )
            .unwrap_or_else(|| format!("Series {}", s_idx + 1));
            let mut points = Vec::new();
            if let Some(raw_pts) = get_own(entry, "points")
                .or_else(|| get_own(entry, "data"))
                .and_then(Value::as_array)
            {
                for pt in raw_pts.iter().take(max_pts) {
                    if let Some(arr) = pt.as_array()
                        && arr.len() >= 2
                        && let (Some(x), Some(y)) = (
                            read_finite_number(arr.first()),
                            read_finite_number(arr.get(1)),
                        )
                    {
                        points.push(NormalizedChartPoint { x, y, label: None });
                    } else if let Some(rec) = pt.as_object()
                        && let (Some(x), Some(y)) = (
                            read_finite_number(get_own(rec, x_key.unwrap_or("x"))),
                            read_finite_number(get_own(rec, value_key.unwrap_or("y"))),
                        )
                    {
                        let lbl = clamp_string(
                            get_own(rec, "label").or_else(|| get_own(rec, "name")),
                            MAX_LABEL_CHARS,
                        );
                        points.push(NormalizedChartPoint { x, y, label: lbl });
                    }
                }
            }
            if !points.is_empty() {
                let values = points.iter().map(|p| Some(p.y)).collect();
                out.push(NormalizedChartSeries {
                    name,
                    values,
                    points: Some(points),
                    color: sanitize_hex_color(get_own(entry, "color")),
                    color_index: s_idx % PALETTE_COLOR_COUNT,
                    value_prefix: clamp_string(get_own(entry, "valuePrefix"), 16),
                    value_suffix: clamp_string(get_own(entry, "valueSuffix"), 16),
                });
            }
        }
    } else if let Some(rows) = raw_data.filter(|r| !r.is_empty()) {
        let mut points = Vec::new();
        for row in rows.iter().take(MAX_POINTS) {
            if let (Some(x), Some(y)) = (
                read_finite_number(get_own(row, x_key.unwrap_or("x"))),
                read_finite_number(get_own(row, value_key.unwrap_or("y"))),
            ) {
                let lbl = clamp_string(
                    get_own(row, "label").or_else(|| get_own(row, "name")),
                    MAX_LABEL_CHARS,
                );
                points.push(NormalizedChartPoint { x, y, label: lbl });
            }
        }
        if !points.is_empty() {
            let values = points.iter().map(|p| Some(p.y)).collect();
            out.push(NormalizedChartSeries {
                name: fallback_name.unwrap_or("Points").to_owned(),
                values,
                points: Some(points),
                color: None,
                color_index: 0,
                value_prefix: None,
                value_suffix: None,
            });
        }
    }
}

fn extract_table_data_series(
    rows: &[&Map<String, Value>],
    raw_series: Option<&[&Map<String, Value>]>,
    x_key: Option<&str>,
    value_key: Option<&str>,
    y_label: Option<&str>,
    labels: &mut Vec<String>,
    out: &mut Vec<NormalizedChartSeries>,
) {
    let first_row = rows[0];
    let resolved_x = x_key.map(str::to_owned).or_else(|| {
        first_row
            .keys()
            .find(|k| {
                !is_banned_key(k)
                    && matches!(
                        k.to_ascii_lowercase().as_str(),
                        "label" | "name" | "category" | "x" | "date" | "month" | "quarter"
                    )
            })
            .cloned()
            .or_else(|| {
                first_row
                    .iter()
                    .find(|(k, v)| !is_banned_key(k) && v.is_string())
                    .map(|(k, _)| k.clone())
            })
            .or_else(|| first_row.keys().find(|k| !is_banned_key(k)).cloned())
    });

    let slice_rows = &rows[..rows.len().min(MAX_POINTS)];
    if labels.is_empty()
        && let Some(xk) = resolved_x.as_deref()
    {
        *labels = slice_rows
            .iter()
            .enumerate()
            .map(|(i, row)| read_label(get_own(row, xk), i))
            .collect();
    }

    if let Some(entries) = raw_series.filter(|s| !s.is_empty()) {
        let limited = &entries[..entries.len().min(MAX_SERIES)];
        let max_pts = slice_rows
            .len()
            .min(MAX_POINTS)
            .min((MAX_TOTAL_PRIMITIVES / limited.len().max(1)).max(1));
        labels.truncate(max_pts);
        for (s_idx, entry) in limited.iter().enumerate() {
            let data_key = clamp_string(
                get_own(entry, "dataKey")
                    .or_else(|| get_own(entry, "key"))
                    .or_else(|| get_own(entry, "yKey")),
                MAX_LABEL_CHARS,
            );
            let name = clamp_string(
                get_own(entry, "name").or_else(|| get_own(entry, "label")),
                MAX_LABEL_CHARS,
            )
            .or_else(|| data_key.clone())
            .unwrap_or_else(|| format!("Series {}", s_idx + 1));
            let vals: Vec<Option<f64>> = slice_rows
                .iter()
                .take(max_pts)
                .map(|row| {
                    data_key
                        .as_deref()
                        .and_then(|dk| read_finite_number(get_own(row, dk)))
                })
                .collect();
            out.push(NormalizedChartSeries {
                name,
                values: vals,
                points: None,
                color: sanitize_hex_color(get_own(entry, "color")),
                color_index: s_idx % PALETTE_COLOR_COUNT,
                value_prefix: clamp_string(get_own(entry, "valuePrefix"), 16),
                value_suffix: clamp_string(get_own(entry, "valueSuffix"), 16),
            });
        }
    } else {
        let resolved_val = value_key.map(str::to_owned).or_else(|| {
            first_row
                .iter()
                .find(|(k, v)| {
                    !is_banned_key(k)
                        && resolved_x.as_deref() != Some(k.as_str())
                        && read_finite_number(Some(v)).is_some()
                })
                .map(|(k, _)| k.clone())
        });
        if let Some(vk) = resolved_val {
            let vals: Vec<Option<f64>> = slice_rows
                .iter()
                .map(|row| read_finite_number(get_own(row, &vk)))
                .collect();
            let clamped_vk: String = vk.chars().take(MAX_LABEL_CHARS).collect();
            out.push(NormalizedChartSeries {
                name: y_label.map(str::to_owned).unwrap_or(clamped_vk),
                values: vals,
                points: None,
                color: None,
                color_index: 0,
                value_prefix: None,
                value_suffix: None,
            });
        }
    }
}

fn normalize_pie_series(
    labels: &mut Vec<String>,
    series: &mut Vec<NormalizedChartSeries>,
) -> Result<(), ChartParseError> {
    let Some(first) = series.first().cloned() else {
        return Err(ChartParseError::new("Pie chart requires numeric values"));
    };
    let count = labels.len().max(first.values.len());
    let mut pairs: Vec<(String, f64)> = Vec::with_capacity(count);
    for i in 0..count {
        let val = first.values.get(i).copied().flatten().unwrap_or(0.0);
        let clamped = if val > 0.0 { val } else { 0.0 };
        let lbl = labels
            .get(i)
            .cloned()
            .unwrap_or_else(|| format!("#{}", i + 1));
        pairs.push((lbl, clamped));
    }
    if !pairs.iter().any(|(_, v)| *v > 0.0) {
        return Err(ChartParseError::new("Pie chart has no positive values"));
    }
    if pairs.len() > MAX_PIE_SLICES {
        let other_total: f64 = pairs[MAX_PIE_SLICES - 1..].iter().map(|(_, v)| *v).sum();
        pairs.truncate(MAX_PIE_SLICES - 1);
        if other_total > 0.0 {
            pairs.push(("Other".to_owned(), other_total));
        }
    }
    *labels = pairs.iter().map(|(l, _)| l.clone()).collect();
    *series = vec![NormalizedChartSeries {
        values: pairs.into_iter().map(|(_, v)| Some(v)).collect(),
        ..first
    }];
    Ok(())
}

fn compute_axes(
    chart_type: ChartType,
    series: &[NormalizedChartSeries],
) -> (Option<AxisRange>, Option<AxisRange>) {
    match chart_type {
        ChartType::Pie | ChartType::Donut | ChartType::Kpi | ChartType::Table => (None, None),
        ChartType::Scatter => {
            let mut min_x = f64::INFINITY;
            let mut max_x = f64::NEG_INFINITY;
            let mut min_y = f64::INFINITY;
            let mut max_y = f64::NEG_INFINITY;
            for s in series {
                if let Some(pts) = &s.points {
                    for p in pts {
                        min_x = min_x.min(p.x);
                        max_x = max_x.max(p.x);
                        min_y = min_y.min(p.y);
                        max_y = max_y.max(p.y);
                    }
                }
            }
            (
                Some(compute_nice_axis_range(min_x, max_x, false)),
                Some(compute_nice_axis_range(min_y, max_y, false)),
            )
        }
        ChartType::StackedBar => {
            let len = series.first().map_or(0, |s| s.values.len());
            let mut min_v = 0.0f64;
            let mut max_v = 0.0f64;
            for i in 0..len {
                let mut pos_sum = 0.0;
                let mut neg_sum = 0.0;
                for s in series {
                    if let Some(v) = s.values.get(i).copied().flatten() {
                        if v >= 0.0 {
                            pos_sum += v;
                        } else {
                            neg_sum += v;
                        }
                    }
                }
                max_v = max_v.max(pos_sum);
                min_v = min_v.min(neg_sum);
            }
            (None, Some(compute_nice_axis_range(min_v, max_v, true)))
        }
        ChartType::Bar | ChartType::GroupedBar | ChartType::Line | ChartType::Area => {
            let mut min_v = f64::INFINITY;
            let mut max_v = f64::NEG_INFINITY;
            for s in series {
                for v in s.values.iter().flatten() {
                    min_v = min_v.min(*v);
                    max_v = max_v.max(*v);
                }
            }
            let include_zero = matches!(
                chart_type,
                ChartType::Bar | ChartType::GroupedBar | ChartType::Area
            );
            (
                None,
                Some(compute_nice_axis_range(min_v, max_v, include_zero)),
            )
        }
    }
}

fn normalize_chart_type(
    raw_type: Option<&Value>,
    raw_orientation: Option<&Value>,
    raw_layout: Option<&Value>,
    raw_horizontal: Option<&Value>,
) -> Option<(ChartType, ChartOrientation)> {
    let key: String = raw_type?
        .as_str()?
        .trim()
        .to_ascii_lowercase()
        .chars()
        .map(|c| {
            if c == '_' || c.is_whitespace() {
                '-'
            } else {
                c
            }
        })
        .collect();
    let mut orientation = ChartOrientation::Vertical;
    let chart_type = match key.as_str() {
        "bar" | "column" => ChartType::Bar,
        "horizontal-bar" | "horizontalbar" | "hbar" => {
            orientation = ChartOrientation::Horizontal;
            ChartType::Bar
        }
        "grouped-bar" | "groupedbar" | "grouped-column" | "groupedcolumn" | "grouped" => {
            ChartType::GroupedBar
        }
        "stacked-bar" | "stackedbar" | "stacked-column" | "stackedcolumn" | "stacked" => {
            ChartType::StackedBar
        }
        "line" => ChartType::Line,
        "area" => ChartType::Area,
        "pie" => ChartType::Pie,
        "donut" | "doughnut" => ChartType::Donut,
        "scatter" => ChartType::Scatter,
        _ => return None,
    };

    if matches!(
        chart_type,
        ChartType::Bar | ChartType::GroupedBar | ChartType::StackedBar
    ) {
        if raw_orientation
            .and_then(Value::as_str)
            .is_some_and(|s| s.trim().eq_ignore_ascii_case("horizontal"))
            || raw_horizontal.and_then(Value::as_bool) == Some(true)
            || raw_layout
                .and_then(Value::as_str)
                .is_some_and(|s| s.trim().eq_ignore_ascii_case("vertical"))
        {
            orientation = ChartOrientation::Horizontal;
        }
    } else {
        orientation = ChartOrientation::Vertical;
    }

    Some((chart_type, orientation))
}

pub(super) fn is_banned_key(key: &str) -> bool {
    BANNED_KEYS.contains(&key)
}

pub(super) fn get_own<'a>(obj: &'a Map<String, Value>, key: &str) -> Option<&'a Value> {
    if is_banned_key(key) {
        return None;
    }
    obj.get(key)
}

pub(super) fn read_finite_number(value: Option<&Value>) -> Option<f64> {
    let num = match value? {
        Value::Number(n) => n.as_f64()?,
        Value::String(s) if !s.trim().is_empty() => s.trim().parse::<f64>().ok()?,
        _ => return None,
    };
    (num.is_finite() && num.abs() <= MAX_REPRESENTABLE_MAGNITUDE).then_some(num)
}

fn sanitize_hex_color(value: Option<&Value>) -> Option<String> {
    let trimmed = value?.as_str()?.trim();
    let hex = trimmed.strip_prefix('#')?;
    if matches!(hex.len(), 3 | 4 | 6 | 8) && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        Some(trimmed.to_owned())
    } else {
        None
    }
}

pub(super) fn clamp_string(value: Option<&Value>, max_chars: usize) -> Option<String> {
    let raw = value?.as_str()?;
    let collapsed: String = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        None
    } else {
        Some(collapsed.chars().take(max_chars).collect())
    }
}
