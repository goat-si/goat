//! OTLP/HTTP JSON export (`docs/operations/otlp-telemetry.md`) requires [ENDPOINT_ENV].
//! Ignore ambient `OTEL_*` settings. When disabled there is no layer, client, task, timer or
//! [http::traced] middleware. Export only static span and metric names and allowlisted keys
//! with validated values. Exclude log messages, prompts, thread IDs, paths, tool and server names.

mod config;
mod encode;
pub mod http;
mod layer;
mod redact;
mod worker;

#[cfg(test)]
mod tests;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

pub use crate::otlp_config::{
    OtlpConfigError, OtlpExportConfig, OtlpProtocol, OtlpSignals, ValidatedOtlpExport,
};
pub use config::{
    Config, ConfigError, ENDPOINT_ENV, HEADERS_ENV, PROTOCOL_ENV, RESOURCE_ATTRIBUTES_ENV,
    SIGNALS_ENV, take_env,
};
pub use layer::OtlpLayer;
pub use worker::{Running, Worker};

/// Finished spans that wait for the next request. More are dropped and counted.
const QUEUE_SPANS: usize = 2_048;

static ON: AtomicBool = AtomicBool::new(false);

/// Whether this process exports.
pub fn is_on() -> bool {
    ON.load(Ordering::Relaxed)
}

/// Counters the layer and the worker share.
#[derive(Default)]
struct Counters {
    warnings: AtomicU64,
    errors: AtomicU64,
    spans_dropped: AtomicU64,
}

/// Install the subscriber layer and call [Worker::spawn] once a runtime is available.
pub fn exporter(config: Config) -> (OtlpLayer, Worker) {
    ON.store(true, Ordering::Relaxed);
    goat2_engine_api::process::set_telemetry_export_enabled(true);
    let counters = Arc::new(Counters::default());
    let (sender, receiver) = tokio::sync::mpsc::channel(QUEUE_SPANS);
    (
        OtlpLayer::new(sender, counters.clone()),
        Worker::new(config, receiver, counters),
    )
}
