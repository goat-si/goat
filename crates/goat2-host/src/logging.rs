//! The host's log subscriber (stderr, GOAT2_LOG).
//!
//! WebSocket frames carry secrets (the relay credential, sign-in answers), and the transport
//! (tungstenite, through axum) logs every received message whole at trace level. Its debug and
//! trace lines are dropped here whatever GOAT2_LOG asks for; its warnings and errors stay.

use tracing_subscriber::{Layer, filter::EnvFilter, fmt::MakeWriter, layer::SubscriberExt};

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
    let fmt_layer = tracing_subscriber::fmt::layer()
        .with_writer(writer)
        .with_ansi(ansi)
        .with_filter(tracing_subscriber::filter::filter_fn(allowed));
    let host_layer = host_log.map(|log| {
        log.tracing_layer()
            .with_filter(tracing_subscriber::filter::filter_fn(allowed))
    });
    tracing_subscriber::registry()
        .with(filter)
        .with(fmt_layer)
        .with(host_layer)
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
