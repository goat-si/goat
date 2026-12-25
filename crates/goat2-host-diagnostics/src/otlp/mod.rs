//! Opt-in export of host traces and metrics to a person's own collector, as OTLP/HTTP with JSON bodies
//! (docs/operations/otlp-telemetry.md).
//!
//! Off unless [ENDPOINT_ENV] is set, and then nothing of this module exists at run time: no layer, client, task or
//! timer, and [http::traced] adds no middleware. The usual OTEL_* variables are not read, because a shell often has
//! them for other programs.
//!
//! What leaves the machine is an allowlist ([redact]): span and metric names are compile-time strings, and an attribute
//! goes out only when its key is listed and its value has the listed shape. Log messages, prompts, thread ids, paths,
//! tool and server names never do, and no setting changes that.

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

pub use config::{Config, ConfigError, ENDPOINT_ENV, HEADERS_ENV, take_env};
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

/// The two halves of the export: the layer for the log subscriber and the worker that sends, which [Worker::spawn]
/// starts once there is a runtime.
pub fn exporter(config: Config) -> (OtlpLayer, Worker) {
    ON.store(true, Ordering::Relaxed);
    let counters = Arc::new(Counters::default());
    let (sender, receiver) = tokio::sync::mpsc::channel(QUEUE_SPANS);
    (
        OtlpLayer::new(sender, counters.clone()),
        Worker::new(config, receiver, counters),
    )
}
