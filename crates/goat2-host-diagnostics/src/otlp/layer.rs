//! The subscriber layer: turns the host's spans into records and counts its warnings and errors.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Instant, SystemTime};

use tokio::sync::mpsc::Sender;
use tracing::field::{Field, Visit};
use tracing::{Level, Metadata, Subscriber, span};
use tracing_subscriber::Layer;
use tracing_subscriber::filter::{LevelFilter, filter_fn};
use tracing_subscriber::layer::Context;
use tracing_subscriber::registry::LookupSpan;

use super::Counters;
use super::redact::{Value, allowed};

/// Warnings and errors listed on one span. More are counted.
const MAX_EVENTS: usize = 16;

/// A warning or an error inside a span: its level and the module it came from, never its message.
#[derive(Debug, Clone)]
pub(super) struct SpanEvent {
    pub at: SystemTime,
    pub level: &'static str,
    pub module: &'static str,
}

#[derive(Debug, Clone)]
pub(super) struct SpanRecord {
    pub trace_id: [u8; 16],
    pub span_id: [u8; 8],
    pub parent_id: Option<[u8; 8]>,
    pub name: &'static str,
    pub start: SystemTime,
    pub end: SystemTime,
    pub attributes: Vec<(&'static str, Value)>,
    pub dropped_attributes: u32,
    pub events: Vec<SpanEvent>,
    pub dropped_events: u32,
    pub failed: bool,
}

struct Open {
    record: SpanRecord,
    since: Instant,
}

/// What a child span needs. It stays when [Open] is sent, for work that goes on after a response.
struct Ids {
    trace: [u8; 16],
    span: [u8; 8],
}

/// What the layer looks at: GOAT's own spans from info up, and every warning and error. Its own are left out, so a
/// failing export never reports itself.
fn exports(meta: &Metadata<'_>) -> bool {
    let own = meta
        .target()
        .starts_with(concat!(env!("CARGO_CRATE_NAME"), "::otlp"));
    if meta.is_span() {
        !own && *meta.level() <= Level::INFO && meta.target().starts_with("goat2")
    } else {
        !own && *meta.level() <= Level::WARN
    }
}

/// See the module.
pub struct OtlpLayer {
    queue: Sender<SpanRecord>,
    pub(super) counters: Arc<Counters>,
}

impl OtlpLayer {
    pub(super) fn new(queue: Sender<SpanRecord>, counters: Arc<Counters>) -> Self {
        Self { queue, counters }
    }

    /// The layer with the filter it needs: only what [exports] takes, whatever other layers show.
    pub fn filtered<S: Subscriber + for<'a> LookupSpan<'a>>(self) -> impl Layer<S> {
        self.with_filter(filter_fn(exports).with_max_level_hint(LevelFilter::INFO))
    }
}

impl<S: Subscriber + for<'a> LookupSpan<'a>> Layer<S> for OtlpLayer {
    fn on_new_span(&self, attrs: &span::Attributes<'_>, id: &span::Id, ctx: Context<'_, S>) {
        let Some(span) = ctx.span(id) else { return };
        let parent = span.parent().and_then(|parent| {
            let extensions = parent.extensions();
            let ids = extensions.get::<Ids>()?;
            Some((ids.trace, ids.span))
        });
        let [a, b, c, d, e, f, g, h, ..] = *uuid::Uuid::new_v4().as_bytes();
        let now = SystemTime::now();
        let mut record = SpanRecord {
            trace_id: parent.map_or_else(|| *uuid::Uuid::new_v4().as_bytes(), |(trace, _)| trace),
            span_id: [a, b, c, d, e, f, g, h],
            parent_id: parent.map(|(_, span)| span),
            name: attrs.metadata().name(),
            start: now,
            end: now,
            attributes: Vec::new(),
            dropped_attributes: 0,
            events: Vec::new(),
            dropped_events: 0,
            failed: false,
        };
        attrs.record(&mut record);
        let mut extensions = span.extensions_mut();
        extensions.insert(Ids {
            trace: record.trace_id,
            span: record.span_id,
        });
        extensions.insert(Open {
            record,
            since: Instant::now(),
        });
    }

    fn on_record(&self, id: &span::Id, values: &span::Record<'_>, ctx: Context<'_, S>) {
        if let Some(span) = ctx.span(id)
            && let Some(open) = span.extensions_mut().get_mut::<Open>()
        {
            values.record(&mut open.record);
            // The response is out. Work the request leaves behind can hold the span for as long as the host runs.
            let answered = |(key, _): &(&str, Value)| *key == super::http::STATUS;
            if open.record.name != super::http::SPAN || !open.record.attributes.iter().any(answered)
            {
                return;
            }
        } else {
            return;
        }
        self.finish(id, &ctx);
    }

    fn on_event(&self, event: &tracing::Event<'_>, ctx: Context<'_, S>) {
        let failed = *event.metadata().level() == Level::ERROR;
        let counter = if failed {
            &self.counters.errors
        } else {
            &self.counters.warnings
        };
        counter.fetch_add(1, Ordering::Relaxed);
        let Some(span) = ctx.event_span(event) else {
            return;
        };
        let mut extensions = span.extensions_mut();
        let Some(Open { record, .. }) = extensions.get_mut::<Open>() else {
            return;
        };
        record.failed |= failed;
        if record.events.len() < MAX_EVENTS {
            record.events.push(SpanEvent {
                at: SystemTime::now(),
                level: event.metadata().level().as_str(),
                module: event.metadata().target(),
            });
        } else {
            record.dropped_events += 1;
        }
    }

    fn on_close(&self, id: span::Id, ctx: Context<'_, S>) {
        self.finish(&id, &ctx);
    }
}

impl OtlpLayer {
    /// Queues the span's record, once.
    fn finish<S: Subscriber + for<'a> LookupSpan<'a>>(&self, id: &span::Id, ctx: &Context<'_, S>) {
        let open = ctx
            .span(id)
            .and_then(|span| span.extensions_mut().remove::<Open>());
        let Some(Open { mut record, since }) = open else {
            return;
        };
        record.end = record.start + since.elapsed();
        if self.queue.try_send(record).is_err() {
            self.counters.spans_dropped.fetch_add(1, Ordering::Relaxed);
        }
    }
}

impl SpanRecord {
    fn set(&mut self, field: &Field, value: Option<Value>) {
        match value.and_then(|value| allowed(field.name(), value)) {
            Some((key, value)) => {
                self.attributes.retain(|(name, _)| *name != key);
                self.attributes.push((key, value));
            }
            None => self.dropped_attributes = self.dropped_attributes.saturating_add(1),
        }
    }
}

/// Only text and whole numbers can be on the allowlist. Everything else is counted as dropped without being formatted.
impl Visit for SpanRecord {
    fn record_str(&mut self, field: &Field, value: &str) {
        self.set(field, Some(Value::Text(value.to_owned())));
    }

    fn record_i64(&mut self, field: &Field, value: i64) {
        self.set(field, Some(Value::Number(value)));
    }

    fn record_u64(&mut self, field: &Field, value: u64) {
        self.set(field, i64::try_from(value).ok().map(Value::Number));
    }

    fn record_debug(&mut self, field: &Field, _: &dyn std::fmt::Debug) {
        self.set(field, None);
    }
}
