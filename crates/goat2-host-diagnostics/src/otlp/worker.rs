//! The task that sends: spans in batches, metrics once a minute, a last flush at shutdown.

use std::future::pending;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant, SystemTime};

use reqwest::StatusCode;
use reqwest::header::{CONTENT_TYPE, RETRY_AFTER};
use serde_json::Value as Json;
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;

use super::layer::SpanRecord;
use super::{Config, Counters, encode};

const BATCH_SPANS: usize = 512;
/// The longest a finished span waits for others.
const BATCH_WAIT: Duration = Duration::from_secs(5);
const METRICS_EVERY: Duration = Duration::from_secs(60);
const REQUEST_LIMIT: Duration = Duration::from_secs(10);
const TRIES: u32 = 3;
const RETRY_WAIT_MAX: Duration = Duration::from_secs(30);
const FLUSH_LIMIT: Duration = Duration::from_secs(2);

/// The half of an export that sends. It does nothing until [Worker::spawn].
pub struct Worker {
    config: Config,
    queue: mpsc::Receiver<SpanRecord>,
    counters: Arc<Counters>,
    started: (Instant, SystemTime),
}

/// A running export.
pub struct Running {
    stop: watch::Sender<bool>,
    task: JoinHandle<()>,
}

impl Running {
    /// Sends what is left, for at most two seconds.
    pub async fn shutdown(self) {
        self.shutdown_within(FLUSH_LIMIT).await;
    }

    pub(super) async fn shutdown_within(mut self, limit: Duration) {
        self.stop.send_replace(true);
        if tokio::time::timeout(limit, &mut self.task).await.is_err() {
            self.task.abort();
        }
    }
}

impl Worker {
    pub(super) fn new(
        config: Config,
        queue: mpsc::Receiver<SpanRecord>,
        counters: Arc<Counters>,
    ) -> Self {
        Self {
            config,
            queue,
            counters,
            started: (Instant::now(), SystemTime::now()),
        }
    }

    /// Starts sending on the current runtime. None when no HTTP client can be made, which is logged.
    pub fn spawn(self) -> Option<Running> {
        let (stop, stopping) = watch::channel(false);
        let resource = encode::resource_with_attributes(
            &goat2_host_kit::build_info::version(),
            &uuid::Uuid::new_v4().to_string(),
            &self.config.resource_attributes,
        );
        let sender = Sender::new(self.config, stopping.clone())?;
        let export = Export {
            sender,
            resource,
            counters: self.counters,
            started: self.started,
            batch: Vec::new(),
        };
        Some(Running {
            stop,
            task: tokio::spawn(export.run(self.queue, stopping)),
        })
    }
}

struct Export {
    sender: Sender,
    resource: Json,
    counters: Arc<Counters>,
    started: (Instant, SystemTime),
    batch: Vec<SpanRecord>,
}

impl Export {
    async fn run(
        mut self,
        mut queue: mpsc::Receiver<SpanRecord>,
        mut stopping: watch::Receiver<bool>,
    ) {
        let first = tokio::time::Instant::now() + METRICS_EVERY;
        let mut metrics = tokio::time::interval_at(first, METRICS_EVERY);
        metrics.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut due = None;
        loop {
            let room = BATCH_SPANS - self.batch.len();
            let batch_due = async {
                match due {
                    Some(at) => tokio::time::sleep_until(at).await,
                    None => pending().await,
                }
            };
            tokio::select! {
                () = asked_to_stop(&mut stopping) => break,
                received = queue.recv_many(&mut self.batch, room) => {
                    if received == 0 {
                        break;
                    }
                    if self.batch.len() < BATCH_SPANS {
                        due.get_or_insert_with(|| tokio::time::Instant::now() + BATCH_WAIT);
                        continue;
                    }
                    self.send_spans().await;
                    due = None;
                }
                () = batch_due => {
                    self.send_spans().await;
                    due = None;
                }
                _ = metrics.tick() => self.send_metrics().await,
            }
        }
        while let Ok(record) = queue.try_recv() {
            self.batch.push(record);
        }
        self.send_spans().await;
        self.send_metrics().await;
    }

    async fn send_spans(&mut self) {
        let batch = std::mem::take(&mut self.batch);
        if !self.sender.config.signals.traces {
            return;
        }
        for spans in batch.chunks(BATCH_SPANS) {
            let body = encode::traces(&self.resource, spans);
            if !self.sender.send("traces", &body).await {
                self.counters
                    .spans_dropped
                    .fetch_add(spans.len() as u64, Ordering::Relaxed);
            }
        }
    }

    async fn send_metrics(&mut self) {
        if !self.sender.config.signals.metrics {
            return;
        }
        let sample = encode::Sample {
            uptime_secs: self.started.0.elapsed().as_secs(),
            resident_bytes: crate::memtrace::self_rss_bytes(),
            log_events: [
                ("warn", self.counters.warnings.load(Ordering::Relaxed)),
                ("error", self.counters.errors.load(Ordering::Relaxed)),
            ],
            tool_calls: crate::mcp_telemetry::tool_calls_by_transport(),
            spans_dropped: self.counters.spans_dropped.load(Ordering::Relaxed),
        };
        let body = encode::metrics(&self.resource, self.started.1, SystemTime::now(), &sample);
        self.sender.send("metrics", &body).await;
    }
}

pub(super) struct Sender {
    client: reqwest::Client,
    config: Config,
    /// The last request did not get through. One warning per outage.
    failing: bool,
    /// At shutdown a request is tried once.
    stopping: watch::Receiver<bool>,
}

impl Sender {
    pub(super) fn new(config: Config, stopping: watch::Receiver<bool>) -> Option<Self> {
        let mut client = reqwest::Client::builder()
            .timeout(REQUEST_LIMIT)
            // A redirect would hand the headers to an address nobody checked.
            .redirect(reqwest::redirect::Policy::none());
        if config.loopback {
            client = client.no_proxy();
        }
        let Ok(client) = client.build() else {
            tracing::warn!("telemetry export is off: no HTTP client could be made");
            return None;
        };
        Some(Self {
            client,
            config,
            failing: false,
            stopping,
        })
    }

    /// Whether the collector took `body`.
    pub(super) async fn send(&mut self, signal: &str, body: &Json) -> bool {
        let body = body.to_string();
        let mut problem = String::new();
        for attempt in 1..=TRIES {
            let sent = self
                .client
                .post(self.config.url(signal))
                .headers(self.config.headers.clone())
                .header(CONTENT_TYPE, "application/json")
                .body(body.clone())
                .send()
                .await;
            let mut wait = Duration::from_secs(u64::from(attempt).pow(2));
            match sent {
                Ok(answer) if answer.status().is_success() => {
                    if std::mem::take(&mut self.failing) {
                        tracing::warn!("telemetry export works again");
                    }
                    return true;
                }
                Ok(answer) => {
                    problem = format!("the collector answered {}", answer.status().as_u16());
                    if !may_pass_later(answer.status()) {
                        break;
                    }
                    let asked = answer
                        .headers()
                        .get(RETRY_AFTER)
                        .and_then(|value| value.to_str().ok()?.trim().parse().ok())
                        .map(Duration::from_secs);
                    wait = asked.unwrap_or(wait).min(RETRY_WAIT_MAX);
                }
                // Its text can hold the address.
                Err(error) if error.is_timeout() => {
                    "the collector did not answer in time".clone_into(&mut problem)
                }
                Err(_) => "the collector cannot be reached".clone_into(&mut problem),
            }
            if attempt == TRIES {
                break;
            }
            let stop = asked_to_stop(&mut self.stopping);
            if tokio::time::timeout(wait, stop).await.is_ok() {
                break;
            }
        }
        if !std::mem::replace(&mut self.failing, true) {
            tracing::warn!(signal, "telemetry export failed: {problem}");
        }
        false
    }
}

/// Returns at the shutdown, or when nobody is left to ask for one.
async fn asked_to_stop(stopping: &mut watch::Receiver<bool>) {
    let _ = stopping.wait_for(|stop| *stop).await;
}

/// The answers OTLP/HTTP lets a client retry.
fn may_pass_later(status: StatusCode) -> bool {
    matches!(status.as_u16(), 429 | 502 | 503 | 504)
}
