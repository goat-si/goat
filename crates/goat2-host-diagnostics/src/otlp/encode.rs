//! OTLP 1.x request bodies in its JSON encoding: ids in hex, 64-bit numbers as strings, enums as numbers.

use std::collections::BTreeMap;
use std::time::{SystemTime, UNIX_EPOCH};

use goat2_host_kit::primitives::hex_encode;
use serde_json::{Value as Json, json};

use super::layer::{SpanEvent, SpanRecord};
use super::redact::Value;

const SCOPE: &str = "goat2-host";
const KIND_INTERNAL: u8 = 1;
const KIND_SERVER: u8 = 2;
const STATUS_ERROR: u8 = 2;
const CUMULATIVE: u8 = 2;

fn nanos(at: SystemTime) -> String {
    at.duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_nanos())
        .to_string()
}

fn text(key: &str, value: &str) -> Json {
    json!({"key": key, "value": {"stringValue": value}})
}

fn attribute((key, value): &(&'static str, Value)) -> Json {
    match value {
        Value::Text(value) => text(key, value),
        Value::Number(value) => json!({"key": key, "value": {"intValue": value.to_string()}}),
    }
}

/// Which program sent this: name, version, OS and a random id of this run. No host name, account or folder.
#[cfg(test)]
pub(super) fn resource(version: &str, instance: &str) -> Json {
    resource_with_attributes(version, instance, &BTreeMap::new())
}

/// Build the OTLP resource object with optional validated custom resource attributes.
pub(super) fn resource_with_attributes(
    version: &str,
    instance: &str,
    extra: &BTreeMap<String, String>,
) -> Json {
    let mut attributes = vec![
        text("service.name", "goat2-host"),
        text("service.version", version),
        text("service.instance.id", instance),
        text("os.type", std::env::consts::OS),
    ];
    for (key, value) in extra {
        attributes.push(text(key, value));
    }
    json!({"attributes": attributes})
}

fn event(event: &SpanEvent) -> Json {
    json!({
        "timeUnixNano": nanos(event.at),
        "name": "log",
        "attributes": [text("log.level", event.level), text("code.namespace", event.module)],
    })
}

fn span(record: &SpanRecord) -> Json {
    let server = record.name == super::http::SPAN;
    let status = record
        .attributes
        .iter()
        .find_map(|(key, value)| match value {
            Value::Number(status) if *key == super::http::STATUS => Some(*status),
            _ => None,
        });
    let failed = record.failed || status.is_some_and(|status| status >= 500);
    let mut span = json!({
        "traceId": hex_encode(&record.trace_id),
        "spanId": hex_encode(&record.span_id),
        "name": record.name,
        "kind": if server { KIND_SERVER } else { KIND_INTERNAL },
        "startTimeUnixNano": nanos(record.start),
        "endTimeUnixNano": nanos(record.end),
        "attributes": record.attributes.iter().map(attribute).collect::<Vec<_>>(),
        "droppedAttributesCount": record.dropped_attributes,
        "events": record.events.iter().map(event).collect::<Vec<_>>(),
        "droppedEventsCount": record.dropped_events,
        "status": if failed { json!({"code": STATUS_ERROR}) } else { json!({}) },
    });
    if let Some(parent) = &record.parent_id {
        span["parentSpanId"] = json!(hex_encode(parent));
    }
    span
}

pub(super) fn traces(resource: &Json, records: &[SpanRecord]) -> Json {
    json!({"resourceSpans": [{
        "resource": resource,
        "scopeSpans": [{
            "scope": {"name": SCOPE},
            "spans": records.iter().map(span).collect::<Vec<_>>(),
        }],
    }]})
}

/// The host's numbers at one moment. The counts only rise while the process lives.
#[derive(Debug, Clone, Default)]
pub(super) struct Sample {
    pub uptime_secs: u64,
    pub resident_bytes: Option<u64>,
    /// By severity.
    pub log_events: [(&'static str, u64); 2],
    /// By transport.
    pub tool_calls: [(&'static str, u64); 3],
    pub spans_dropped: u64,
}

pub(super) fn metrics(
    resource: &Json,
    started: SystemTime,
    now: SystemTime,
    sample: &Sample,
) -> Json {
    let point = |value: u64, attributes: Vec<Json>| {
        json!({
            "attributes": attributes,
            "startTimeUnixNano": nanos(started),
            "timeUnixNano": nanos(now),
            "asInt": value.to_string(),
        })
    };
    let gauge = |name: &str, unit: &str, value: u64| json!({"name": name, "unit": unit, "gauge": {"dataPoints": [point(value, Vec::new())]}});
    let counter = |name: &str, unit: &str, points: Vec<Json>| {
        json!({"name": name, "unit": unit, "sum": {
            "aggregationTemporality": CUMULATIVE,
            "isMonotonic": true,
            "dataPoints": points,
        }})
    };
    let by = |key: &'static str, values: &[(&'static str, u64)]| {
        values
            .iter()
            .map(|(value, count)| point(*count, vec![text(key, value)]))
            .collect::<Vec<_>>()
    };
    let mut all = vec![gauge("goat2.host.uptime", "s", sample.uptime_secs)];
    if let Some(bytes) = sample.resident_bytes {
        all.push(gauge("goat2.host.memory.resident", "By", bytes));
    }
    all.push(counter(
        "goat2.host.log_events",
        "{event}",
        by("severity", &sample.log_events),
    ));
    all.push(counter(
        "goat2.mcp.tool_calls",
        "{call}",
        by("transport", &sample.tool_calls),
    ));
    all.push(counter(
        "goat2.otlp.spans_dropped",
        "{span}",
        vec![point(sample.spans_dropped, Vec::new())],
    ));
    json!({"resourceMetrics": [{
        "resource": resource,
        "scopeMetrics": [{"scope": {"name": SCOPE}, "metrics": all}],
    }]})
}
