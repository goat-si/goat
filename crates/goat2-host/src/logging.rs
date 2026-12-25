//! The host's log subscriber (stderr, GOAT2_LOG).
//!
//! WebSocket frames carry secrets (the relay credential, sign-in answers), and the transport
//! (tungstenite, through axum) logs every received message whole at trace level. Its debug and
//! trace lines are dropped here whatever GOAT2_LOG asks for; its warnings and errors stay.

use tracing_subscriber::filter::{EnvFilter, FilterExt, LevelFilter, filter_fn};
use tracing_subscriber::layer::{Context, Filter, SubscriberExt};
use tracing_subscriber::{Layer, fmt::MakeWriter};

const TRANSPORT_TARGETS: [&str; 3] = ["tungstenite", "tokio_tungstenite", "axum::extract::ws"];

/// Whether a line may be written: everything except the transport's debug and trace lines.
pub fn allowed(meta: &tracing::Metadata<'_>) -> bool {
    let target = meta.target();
    let transport = TRANSPORT_TARGETS.iter().any(|t| {
        target == *t
            || target
                .strip_prefix(t)
                .is_some_and(|rest| rest.starts_with("::"))
    });
    !transport || *meta.level() <= tracing::Level::WARN
}

/// The warnings openraft writes for each failed heartbeat and each failed replication call, by the
/// module they come from. A machine that is off gives one of each every few seconds, for days.
const RAFT_CALL_WARNINGS: [(&str, &str); 3] = [
    (
        "openraft::core::heartbeat::worker",
        "failed to send a heartbeat: ",
    ),
    ("openraft::replication", "ReplicationCore recv RPCError: "),
    (
        "openraft::engine::handler::replication_handler",
        "update progress error: ",
    ),
];

/// Leaves [RAFT_CALL_WARNINGS] out of every output: the control plane's transport reports a peer
/// that does not answer once, then every five minutes. They stay when GOAT2_LOG asks for debug
/// lines. Errors and all other openraft warnings pass.
///
/// This looks at each event. A metadata filter like [allowed] cannot tell these warnings from the
/// others of the same module.
#[derive(Clone, Copy)]
struct RaftCallWarnings {
    show: bool,
}

impl<S: tracing::Subscriber> Layer<S> for RaftCallWarnings {
    fn event_enabled(&self, event: &tracing::Event<'_>, _: Context<'_, S>) -> bool {
        self.passes(event)
    }
}

/// The same for one output only ([subscriber_with_export]).
impl<S> Filter<S> for RaftCallWarnings {
    fn enabled(&self, _: &tracing::Metadata<'_>, _: &Context<'_, S>) -> bool {
        true
    }

    fn event_enabled(&self, event: &tracing::Event<'_>, _: &Context<'_, S>) -> bool {
        self.passes(event)
    }

    fn max_level_hint(&self) -> Option<LevelFilter> {
        Some(LevelFilter::TRACE)
    }
}

impl RaftCallWarnings {
    fn new(filter: &EnvFilter) -> Self {
        Self {
            show: filter
                .max_level_hint()
                .is_none_or(|level| level >= tracing::Level::DEBUG),
        }
    }

    fn passes(&self, event: &tracing::Event<'_>) -> bool {
        struct Finds<'a>(&'a str, bool);
        impl tracing::field::Visit for Finds<'_> {
            fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
                if field.name() == "message" {
                    self.1 = format!("{value:?}").contains(self.0);
                }
            }
        }
        let meta = event.metadata();
        if self.show || *meta.level() != tracing::Level::WARN {
            return true;
        }
        let known = RAFT_CALL_WARNINGS
            .iter()
            .find(|(target, _)| *target == meta.target());
        known.is_none_or(|(_, text)| {
            let mut finds = Finds(text, false);
            event.record(&mut finds);
            !finds.1
        })
    }
}

/// The subscriber main installs: GOAT2_LOG's filter (default warn) and [allowed].
pub fn subscriber<W>(
    filter: EnvFilter,
    writer: W,
    ansi: bool,
) -> impl tracing::Subscriber + Send + Sync
where
    W: for<'w> MakeWriter<'w> + Send + Sync + 'static,
{
    subscriber_with_host_log(filter, writer, ansi, None)
}

/// The subscriber main installs with an optional structured [`crate::diagnostics::HostLogWriter`]
/// layer so host tracing events flow into the rotated `host.jsonl` ring and file alongside stderr.
pub fn subscriber_with_host_log<W>(
    filter: EnvFilter,
    writer: W,
    ansi: bool,
    host_log: Option<crate::diagnostics::HostLogWriter>,
) -> impl tracing::Subscriber + Send + Sync
where
    W: for<'w> MakeWriter<'w> + Send + Sync + 'static,
{
    let raft_calls = RaftCallWarnings::new(&filter);
    let fmt_layer = tracing_subscriber::fmt::layer()
        .with_writer(writer)
        .with_ansi(ansi)
        .with_filter(filter_fn(allowed));
    let host_layer = host_log.map(|log| log.tracing_layer().with_filter(filter_fn(allowed)));
    tracing_subscriber::registry()
        .with(filter)
        .with(raft_calls)
        .with(fmt_layer)
        .with(host_layer)
}

/// [subscriber_with_host_log] with the OTLP export. GOAT2_LOG filters each log output here and not the whole
/// subscriber: its default (warn) would turn off every span the export sends.
pub fn subscriber_with_export<W>(
    filter: EnvFilter,
    writer: W,
    ansi: bool,
    host_log: Option<crate::diagnostics::HostLogWriter>,
    export: crate::diagnostics::otlp::OtlpLayer,
) -> impl tracing::Subscriber + Send + Sync
where
    W: for<'w> MakeWriter<'w> + Send + Sync + 'static,
{
    let raft_calls = RaftCallWarnings::new(&filter);
    // A filter without a level hint would make every crate prepare its trace lines.
    let allowed = filter_fn(allowed).with_max_level_hint(LevelFilter::TRACE);
    let shown = filter.and(allowed).and(raft_calls);
    let fmt_layer = tracing_subscriber::fmt::layer()
        .with_writer(writer)
        .with_ansi(ansi);
    let logs = fmt_layer.and_then(host_log.map(|log| log.tracing_layer()));
    tracing_subscriber::registry()
        .with(logs.with_filter(shown))
        .with(export.filtered())
}

#[cfg(test)]
mod tests {
    use std::io::Write;
    use std::sync::{Arc, Mutex};

    #[derive(Clone, Default)]
    struct Buffer(Arc<Mutex<Vec<u8>>>);
    impl Write for Buffer {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    /// GOAT2_LOG=trace still never writes the transport's received-message lines (tungstenite's
    /// "Received message ..." would carry the relay credential); other trace lines and transport
    /// warnings are written.
    #[test]
    fn transport_payload_lines_never_reach_the_log_even_at_trace() {
        let buffer = Buffer::default();
        let writer = buffer.clone();
        let subscriber = super::subscriber(
            tracing_subscriber::EnvFilter::new("trace"),
            move || writer.clone(),
            false,
        );
        tracing::subscriber::with_default(subscriber, || {
            tracing::trace!(target: "tungstenite::protocol", "Received message SECRET-A");
            tracing::debug!(target: "tokio_tungstenite", "SECRET-B");
            tracing::trace!(target: "axum::extract::ws", "SECRET-C");
            tracing::warn!(target: "tungstenite::protocol", "transport warning kept");
            tracing::trace!(target: "tungstenite_lookalike", "lookalike kept");
            tracing::trace!(target: "goat2_host::ws", "host trace kept");
        });
        let written = String::from_utf8(buffer.0.lock().unwrap().clone()).unwrap();
        assert!(!written.contains("SECRET"), "{written}");
        for kept in [
            "transport warning kept",
            "lookalike kept",
            "host trace kept",
        ] {
            assert!(written.contains(kept), "{written}");
        }
    }

    /// openraft's line per failed call is left out of both logs. Its errors and its other warnings
    /// stay, and so does everything when GOAT2_LOG asks for debug lines.
    #[test]
    fn a_failed_raft_call_is_logged_only_for_debugging() {
        for (filter, shown) in [("warn", 2), ("info", 2), ("warn,openraft=debug", 5)] {
            let dir = tempfile::tempdir().unwrap();
            let host_log = crate::diagnostics::HostLogWriter::open(dir.path()).unwrap();
            let buffer = Buffer::default();
            let writer = buffer.clone();
            let subscriber = super::subscriber_with_host_log(
                tracing_subscriber::EnvFilter::new(filter),
                move || writer.clone(),
                false,
                Some(host_log.clone()),
            );
            tracing::subscriber::with_default(subscriber, || {
                let failed = "Unreachable node: off";
                tracing::warn!(target: "openraft::core::heartbeat::worker", "HeartbeatWorker(id=1, target=2) failed to send a heartbeat: {failed}");
                tracing::warn!(target: "openraft::replication", "ReplicationCore recv RPCError: {failed}, when:(x)");
                tracing::warn!(target: "openraft::engine::handler::replication_handler", "update progress error: {failed}");
                tracing::warn!(target: "openraft::engine::handler::replication_handler", "target node 2 not found in progress tracker");
                tracing::error!(target: "openraft::replication", "ReplicationCore recv RPCError: kept");
            });
            let written = String::from_utf8(buffer.0.lock().unwrap().clone()).unwrap();
            assert_eq!(written.lines().count(), shown, "{filter}: {written}");
            assert!(written.contains("not found in progress"), "{written}");
            assert!(written.contains("RPCError: kept"), "{written}");
            assert_eq!(host_log.recent(10, None, None).len(), shown, "{filter}");
        }
    }

    #[test]
    fn host_log_layer_captures_and_redacts_tracing_events_while_filtering_transport() {
        let dir = tempfile::tempdir().unwrap();
        let host_log = crate::diagnostics::HostLogWriter::open(dir.path()).unwrap();
        let buffer = Buffer::default();
        let writer = buffer.clone();
        let subscriber = super::subscriber_with_host_log(
            tracing_subscriber::EnvFilter::new("trace"),
            move || writer.clone(),
            false,
            Some(host_log.clone()),
        );
        let fake_sk = "sk-proj-ABCDEFGHIJKLMNOP1234567890";
        tracing::subscriber::with_default(subscriber, || {
            tracing::trace!(target: "tungstenite::protocol", "Received message SECRET-WS");
            tracing::warn!(
                target: "goat2_host::test",
                token = fake_sk,
                code = 503u64,
                "upstream warning with key={fake_sk}"
            );
            tracing::error!(target: "goat2_host::test", "fatal diagnostic line");
        });

        let entries = host_log.recent(10, None, None);
        assert_eq!(entries.len(), 2, "{entries:?}");
        assert_eq!(entries[0].level, crate::diagnostics::HostLogLevel::Warn);
        assert_eq!(entries[0].category, "goat2_host::test");
        assert!(!entries[0].message.contains(fake_sk), "{:?}", entries[0]);
        let fields_json = serde_json::to_string(&entries[0].fields).unwrap();
        assert!(!fields_json.contains(fake_sk), "{fields_json}");
        assert!(fields_json.contains("503"), "{fields_json}");
        assert_eq!(entries[1].level, crate::diagnostics::HostLogLevel::Error);
        assert_eq!(entries[1].message, "fatal diagnostic line");

        let on_disk = std::fs::read_to_string(host_log.path()).unwrap();
        assert!(!on_disk.contains("SECRET-WS"), "{on_disk}");
        assert!(!on_disk.contains(fake_sk), "{on_disk}");
    }
}
