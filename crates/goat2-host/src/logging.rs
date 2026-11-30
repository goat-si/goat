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
    tracing_subscriber::registry().with(
        tracing_subscriber::fmt::layer()
            .with_writer(writer)
            .with_ansi(ansi)
            .with_filter(filter)
            .with_filter(tracing_subscriber::filter::filter_fn(allowed)),
    )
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
}
