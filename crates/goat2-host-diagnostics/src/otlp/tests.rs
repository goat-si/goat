use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use axum::Router;
use axum::extract::{Request, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, get};
use serde_json::{Value, json};
use tracing_subscriber::layer::SubscriberExt as _;

use super::*;

const SECRET: &str = "sk-proj-ABCDEFGHIJKLMNOP1234567890";
const PROMPT: &str = "please refactor my billing code";

struct Received {
    path: String,
    headers: HeaderMap,
    body: Value,
}

/// A collector on a free loopback port. It answers with `answers` in turn, then 200.
#[derive(Clone, Default)]
struct Collector {
    received: Arc<Mutex<Vec<Received>>>,
    answers: Arc<Mutex<Vec<Response>>>,
}

impl Collector {
    async fn start(answers: Vec<Response>) -> (Self, String) {
        let collector = Self::default();
        *collector.answers.lock().unwrap() = answers;
        let app = Router::new()
            .route("/{*path}", any(Self::take))
            .with_state(collector.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await });
        (collector, address)
    }

    async fn take(State(collector): State<Self>, request: Request) -> Response {
        let (parts, body) = request.into_parts();
        let body = axum::body::to_bytes(body, usize::MAX).await.unwrap();
        collector.received.lock().unwrap().push(Received {
            path: parts.uri.path().to_owned(),
            headers: parts.headers,
            body: serde_json::from_slice(&body).unwrap_or_default(),
        });
        let mut answers = collector.answers.lock().unwrap();
        if answers.is_empty() {
            StatusCode::OK.into_response()
        } else {
            answers.remove(0)
        }
    }

    fn paths(&self) -> Vec<String> {
        let received = self.received.lock().unwrap();
        received.iter().map(|r| r.path.clone()).collect()
    }

    fn spans(&self) -> Vec<Value> {
        let received = self.received.lock().unwrap();
        let traces = received.iter().filter(|r| r.path == "/v1/traces");
        traces
            .flat_map(|r| {
                let spans = &r.body["resourceSpans"][0]["scopeSpans"][0]["spans"];
                spans.as_array().cloned().unwrap_or_default()
            })
            .collect()
    }

    fn all_text(&self) -> String {
        let received = self.received.lock().unwrap();
        received.iter().map(|r| r.body.to_string()).collect()
    }
}

fn config(endpoint: &str, headers: &str) -> Config {
    Config::parse(Some(endpoint), Some(headers))
        .unwrap()
        .unwrap()
}

/// Exports what `act` traces to `collector`, then shuts the export down.
async fn export(endpoint: &str, headers: &str, act: impl AsyncFnOnce()) {
    let (layer, worker) = exporter(config(endpoint, headers));
    let running = worker.spawn().unwrap();
    {
        let _on =
            tracing::subscriber::set_default(tracing_subscriber::registry().with(layer.filtered()));
        act().await;
    }
    // Long: a loaded machine must not cut the last requests off.
    running.shutdown_within(Duration::from_secs(60)).await;
}

#[test]
fn an_endpoint_is_https_or_on_this_machine_and_holds_no_credential() {
    let parse = |endpoint: &str| Config::parse(Some(endpoint), None);
    for off in [None, Some(""), Some("  ")] {
        assert!(Config::parse(off, Some("a=b")).unwrap().is_none());
    }
    for (endpoint, url) in [
        ("http://127.0.0.1:4318", "http://127.0.0.1:4318/v1/traces"),
        ("http://localhost:4318/", "http://localhost:4318/v1/traces"),
        ("http://[::1]:4318", "http://[::1]:4318/v1/traces"),
        (
            "https://otel.example.com/team/",
            "https://otel.example.com/team/v1/traces",
        ),
    ] {
        assert_eq!(parse(endpoint).unwrap().unwrap().url("traces"), url);
    }
    for (endpoint, error) in [
        ("collector:4318", ConfigError::Endpoint),
        ("ftp://127.0.0.1", ConfigError::Endpoint),
        ("not a url", ConfigError::Endpoint),
        ("https://user:hunter2@example.com", ConfigError::Endpoint),
        ("https://example.com/?key=hunter2", ConfigError::Endpoint),
        ("https://example.com/#hunter2", ConfigError::Endpoint),
        ("http://otel.example.com", ConfigError::PlainHttp),
        ("http://127.0.0.1.example.com", ConfigError::PlainHttp),
        ("http://192.168.0.4:4318", ConfigError::PlainHttp),
    ] {
        let refused = parse(endpoint).unwrap_err();
        assert_eq!(refused, error, "{endpoint}");
        assert!(!refused.to_string().contains("hunter2"));
    }
}

#[test]
fn headers_are_decoded_and_never_shown() {
    let config = config(
        "http://127.0.0.1:1",
        "authorization=Bearer%20hunter2, x-team = a%3Db ,",
    );
    assert_eq!(config.headers["authorization"], "Bearer hunter2");
    assert_eq!(config.headers["x-team"], "a=b");
    assert!(!format!("{config:?} {:?}", config.headers).contains("hunter2"));
    for bad in [
        "authorization",
        "a b=c",
        "x=%zz",
        "x=%4",
        "x=%0a",
        "content-type=text/plain",
        "Host=example.com",
    ] {
        let refused = Config::parse(Some("http://127.0.0.1:1"), Some(bad)).unwrap_err();
        assert_eq!(refused, ConfigError::Headers, "{bad}");
    }
}

#[tokio::test]
async fn spans_leave_with_listed_attributes_only() {
    let (collector, address) = Collector::start(Vec::new()).await;
    export(&address, "authorization=Bearer%20hunter2", async || {
        let outer = tracing::info_span!(
            target: "goat2_host::test",
            "outer",
            prompt = PROMPT,
            api_key = SECRET,
            thread_id = %"thr_1234",
            otp = 123_456u64,
            path = "/home/someone/project",
            "http.route" = "/home/someone/my file",
            "http.request.method" = PROMPT,
            "http.response.status_code" = 123_456u64,
        );
        let _in = outer.enter();
        let _inner = tracing::info_span!(target: "goat2_host::test", "inner").entered();
        tracing::warn!(target: "goat2_host::test", key = SECRET, "{PROMPT}");
        tracing::error!(target: "openraft::test", "{PROMPT}");
        // Not exported: a chatty level, another crate's span and an info line.
        let _chatty = tracing::debug_span!(target: "goat2_host::test", "chatty").entered();
        let _other = tracing::info_span!(target: "hyper::proto", "foreign").entered();
        tracing::info!(target: "goat2_host::test", "{PROMPT}");
    })
    .await;

    let spans = collector.spans();
    assert_eq!(spans.len(), 2, "{spans:?}");
    let (inner, outer) = (&spans[0], &spans[1]);
    assert_eq!(
        (&inner["name"], &outer["name"]),
        (&json!("inner"), &json!("outer"))
    );
    assert_eq!(inner["traceId"], outer["traceId"]);
    assert_eq!(inner["parentSpanId"], outer["spanId"]);
    assert_eq!(outer.get("parentSpanId"), None);
    assert_eq!(outer["traceId"].as_str().unwrap().len(), 32);
    assert_eq!(outer["spanId"].as_str().unwrap().len(), 16);
    assert_eq!(outer["attributes"], json!([]));
    assert_eq!(outer["droppedAttributesCount"], 8);
    let events = inner["events"].as_array().unwrap();
    assert_eq!(events.len(), 2);
    assert_eq!(events[0]["attributes"][0]["value"]["stringValue"], "WARN");
    assert_eq!(
        events[1]["attributes"][1]["value"]["stringValue"],
        "openraft::test"
    );
    assert_eq!(inner["status"]["code"], 2, "an error marks its span");
    assert_eq!(outer["status"], json!({}));

    let sent = collector.all_text();
    for kept_here in [
        SECRET, PROMPT, "billing", "thr_1234", "123456", "someone", "hunter2", "chatty", "foreign",
    ] {
        assert!(!sent.contains(kept_here), "{kept_here}: {sent}");
    }
    let received = collector.received.lock().unwrap();
    assert!(
        received
            .iter()
            .all(|r| r.headers["authorization"] == "Bearer hunter2")
    );
    assert!(
        received
            .iter()
            .all(|r| r.headers["content-type"] == "application/json")
    );
}

#[tokio::test]
async fn a_request_is_one_span_with_its_route_template() {
    let (collector, address) = Collector::start(Vec::new()).await;
    let app = http::with_spans(
        Router::new()
            .route("/api/threads/{id}", get(async || "ok"))
            .route("/broken", get(async || StatusCode::BAD_GATEWAY)),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let host = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await });
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    export(&address, "", async || {
        for (method, path) in [
            ("GET", "/api/threads/thr_1234?token=hunter2"),
            ("GET", "/broken"),
            ("BREW", "/secret/hunter2"),
        ] {
            let method = reqwest::Method::from_bytes(method.as_bytes()).unwrap();
            let request = client.request(method, format!("{host}{path}"));
            request.send().await.unwrap();
        }
    })
    .await;
    let spans = collector.spans();
    let read = |span: &Value| {
        let value = |key: &str| {
            let attributes = span["attributes"].as_array().unwrap();
            let found = attributes.iter().find(|a| a["key"] == key).unwrap();
            let value = found["value"].as_object().unwrap().values().next().unwrap();
            value.as_str().unwrap().to_owned()
        };
        assert_eq!(span["name"], http::SPAN);
        assert_eq!(span["kind"], 2);
        assert_eq!(span["droppedAttributesCount"], 0);
        [http::METHOD, http::ROUTE, http::STATUS].map(value)
    };
    assert_eq!(
        spans.iter().map(read).collect::<Vec<_>>(),
        [
            ["GET", "/api/threads/{id}", "200"],
            ["GET", "/broken", "502"],
            ["_OTHER", "unmatched", "404"],
        ]
    );
    assert_eq!(spans[0]["status"], json!({}));
    assert_eq!(spans[1]["status"]["code"], 2);
    assert!(!collector.all_text().contains("hunter2"));
}

#[tokio::test]
async fn metrics_count_what_the_host_did() {
    let (collector, address) = Collector::start(Vec::new()).await;
    let before = crate::mcp_telemetry::tool_calls_by_transport();
    export(&address, "", async || {
        tracing::warn!(target: "goat2_host::test", "one");
        tracing::warn!(target: "goat2_host::test", "two");
        tracing::error!(target: "goat2_host::test", "three");
        let telemetry = crate::McpTelemetry::new();
        assert!(telemetry.record_tool_call("thr", None, "item", "mcp__goat__goat_call"));
        assert!(!telemetry.record_tool_call("thr", None, "item", "mcp__goat__goat_call"));
    })
    .await;
    assert_eq!(
        collector.paths(),
        ["/v1/metrics"],
        "no span, no traces request"
    );
    let received = collector.received.lock().unwrap();
    let scope = &received[0].body["resourceMetrics"][0]["scopeMetrics"][0];
    let points = |name: &str| {
        let metrics = scope["metrics"].as_array().unwrap();
        let metric = metrics.iter().find(|m| m["name"] == name).unwrap();
        let data = metric.get("sum").or_else(|| metric.get("gauge")).unwrap();
        let points = data["dataPoints"].as_array().unwrap().iter();
        points
            .map(|p| p["asInt"].as_str().unwrap().parse::<u64>().unwrap())
            .collect::<Vec<_>>()
    };
    assert_eq!(points("goat2.host.log_events"), [2, 1]);
    assert_eq!(points("goat2.otlp.spans_dropped"), [0]);
    assert!(points("goat2.host.uptime")[0] < 60);
    // Other tests of this process count calls too.
    assert!(points("goat2.mcp.tool_calls")[0] > before[0].1);
    if cfg!(any(target_os = "linux", target_os = "macos")) {
        assert!(points("goat2.host.memory.resident")[0] > 1_000_000);
    }
    let resource = received[0].body["resourceMetrics"][0]["resource"].to_string();
    for key in [
        "service.name",
        "service.version",
        "service.instance.id",
        "os.type",
    ] {
        assert!(resource.contains(key), "{resource}");
    }
}

/// Only answers that may pass later are tried again, a redirect is never followed, and a shutdown waits for no retry.
#[tokio::test]
async fn retries_follow_the_protocol() {
    let answer = |status: StatusCode, header: &'static str, value: &'static str| {
        (status, [(header, value)]).into_response()
    };
    let busy = |wait| answer(StatusCode::SERVICE_UNAVAILABLE, "retry-after", wait);
    let limited = || answer(StatusCode::TOO_MANY_REQUESTS, "retry-after", "0");
    let moved = || answer(StatusCode::TEMPORARY_REDIRECT, "location", "/elsewhere");
    for (stopping, answers, requests, took) in [
        (false, vec![busy("0"), limited()], 3, true),
        (false, vec![busy("0"), limited(), busy("0")], 3, false),
        (
            false,
            vec![StatusCode::BAD_REQUEST.into_response()],
            1,
            false,
        ),
        (false, vec![moved()], 1, false),
        (true, vec![busy("30")], 1, false),
    ] {
        let (collector, address) = Collector::start(answers).await;
        let (_stop, stopping) = tokio::sync::watch::channel(stopping);
        let mut sender = worker::Sender::new(config(&address, ""), stopping).unwrap();
        assert_eq!(sender.send("traces", &json!({})).await, took);
        assert_eq!(collector.paths(), vec!["/v1/traces"; requests]);
    }
}

/// Something the request started can keep its span for as long as the host runs.
#[test]
fn a_request_ends_with_its_response() {
    let (sender, mut queue) = tokio::sync::mpsc::channel(3);
    let layer = OtlpLayer::new(sender, Arc::new(Counters::default()));
    tracing::subscriber::with_default(
        tracing_subscriber::registry().with(layer.filtered()),
        || {
            let span = tracing::info_span!(
                target: "goat2_host::http",
                "http.server.request",
                "http.response.status_code" = tracing::field::Empty,
            );
            assert!(queue.try_recv().is_err());
            span.record(http::STATUS, 200u16);
            let request = queue.try_recv().unwrap();
            assert_eq!(request.name, http::SPAN);
            drop(tracing::info_span!(target: "goat2_host::test", parent: &span, "later"));
            let later = queue.try_recv().unwrap();
            assert_eq!(later.trace_id, request.trace_id, "one trace");
            assert_eq!(later.parent_id, Some(request.span_id));
            drop(span);
            assert!(queue.try_recv().is_err(), "sent once");
        },
    );
}

#[tokio::test]
async fn a_collector_that_hangs_does_not_hold_up_the_shutdown() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let (layer, worker) = exporter(config(&address, ""));
    let running = worker.spawn().unwrap();
    tracing::subscriber::with_default(
        tracing_subscriber::registry().with(layer.filtered()),
        || drop(tracing::info_span!(target: "goat2_host::test", "one")),
    );
    let began = Instant::now();
    running.shutdown().await;
    assert!(
        began.elapsed() < Duration::from_secs(5),
        "{:?}",
        began.elapsed()
    );
    drop(listener);
}

/// A collector that takes nothing costs a bounded queue: the rest is counted, never kept.
#[test]
fn spans_past_the_queue_are_dropped_and_counted() {
    let (sender, mut queue) = tokio::sync::mpsc::channel(3);
    let counters = Arc::new(Counters::default());
    let layer = OtlpLayer::new(sender, counters.clone());
    tracing::subscriber::with_default(
        tracing_subscriber::registry().with(layer.filtered()),
        || {
            for _ in 0..5 {
                drop(tracing::info_span!(target: "goat2_host::test", "one"));
            }
            let busy = tracing::info_span!(target: "goat2_host::test", "busy").entered();
            for _ in 0..20 {
                tracing::warn!(target: "goat2_host::test", "again");
            }
            queue.try_recv().unwrap();
            drop(busy);
        },
    );
    assert_eq!(counters.spans_dropped.load(Ordering::Relaxed), 2);
    let busy = std::iter::from_fn(|| queue.try_recv().ok()).last().unwrap();
    assert_eq!(
        (busy.name, busy.events.len(), busy.dropped_events),
        ("busy", 16, 4)
    );
}

/// The export's own warnings are not exported, or one failure would feed the next.
#[test]
fn the_export_does_not_report_itself() {
    let (layer, _worker) = exporter(config("http://127.0.0.1:1", ""));
    let counters = layer.counters.clone();
    tracing::subscriber::with_default(
        tracing_subscriber::registry().with(layer.filtered()),
        || {
            tracing::warn!("from inside the module");
            tracing::warn!(target: "goat2_host_diagnostics::doctor", "from beside it");
        },
    );
    assert_eq!(counters.warnings.load(Ordering::Relaxed), 1);
}

#[test]
fn times_and_big_numbers_are_strings() {
    let at = SystemTime::UNIX_EPOCH + Duration::from_nanos(1_790_000_000_123_456_789);
    let sample = encode::Sample::default();
    let body = encode::metrics(&encode::resource("1.2.3", "id"), at, at, &sample);
    let point =
        &body["resourceMetrics"][0]["scopeMetrics"][0]["metrics"][0]["gauge"]["dataPoints"][0];
    assert_eq!(point["timeUnixNano"], "1790000000123456789");
    assert_eq!(point["asInt"], "0");
}
