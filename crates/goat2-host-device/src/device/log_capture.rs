//! Captures this thread's log events, so a test can check what a failure writes to the host log.

use std::fmt::Write as _;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use tracing::field::{Field, Visit};
use tracing::subscriber::Interest;

/// The events logged on this thread while it lives, one `LEVEL key=value ...` line each.
pub(crate) struct LogCapture {
    lines: Arc<Mutex<Vec<String>>>,
    _guard: tracing::subscriber::DefaultGuard,
}

impl LogCapture {
    pub(crate) fn start() -> Self {
        // With at most one live dispatcher tracing caches a call site's interest from whichever thread reaches it
        // first; two that stay registered make every capture see its own thread's events.
        static KEEP: OnceLock<[tracing::Dispatch; 2]> = OnceLock::new();
        KEEP.get_or_init(|| [(); 2].map(|()| tracing::Dispatch::new(Sink(None))));
        let lines = Arc::new(Mutex::new(Vec::new()));
        let guard = tracing::subscriber::set_default(Sink(Some(lines.clone())));
        Self {
            lines,
            _guard: guard,
        }
    }

    /// Warnings so far.
    pub(crate) fn warnings(&self) -> Vec<String> {
        self.lines
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .filter(|line| line.starts_with("WARN "))
            .cloned()
            .collect()
    }

    /// Warnings so far that contain `needle`.
    pub(crate) fn warnings_with(&self, needle: &str) -> Vec<String> {
        let mut lines = self.warnings();
        lines.retain(|line| line.contains(needle));
        lines
    }
}

/// Records events when it has somewhere to put them; without, it is never enabled.
struct Sink(Option<Arc<Mutex<Vec<String>>>>);

impl tracing::Subscriber for Sink {
    fn register_callsite(&self, _: &'static tracing::Metadata<'static>) -> Interest {
        Interest::sometimes()
    }

    fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
        self.0.is_some()
    }

    fn max_level_hint(&self) -> Option<tracing::level_filters::LevelFilter> {
        self.0
            .is_none()
            .then_some(tracing::level_filters::LevelFilter::OFF)
    }

    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }

    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}

    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}

    fn event(&self, event: &tracing::Event<'_>) {
        let Some(lines) = &self.0 else { return };
        let mut line = Line(event.metadata().level().to_string());
        event.record(&mut line);
        lines
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(line.0);
    }

    fn enter(&self, _: &tracing::span::Id) {}

    fn exit(&self, _: &tracing::span::Id) {}
}

struct Line(String);

impl Visit for Line {
    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        let _ = write!(self.0, " {}={value:?}", field.name());
    }

    fn record_str(&mut self, field: &Field, value: &str) {
        let _ = write!(self.0, " {}={value}", field.name());
    }
}
