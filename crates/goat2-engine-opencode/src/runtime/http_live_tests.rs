//! [super::Http] and [super::SseStream] against a live loopback axum server.

use super::*;
use axum::http::{HeaderMap as Headers, StatusCode};
use axum::routing::{get, post};

async fn serve(app: axum::Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    format!("http://{address}")
}

fn header(headers: &Headers, name: &str) -> String {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_owned()
}

#[tokio::test]
async fn json_calls_auth_errors_redirects_and_bounds() {
    let app = axum::Router::new()
        .route(
            "/echo",
            post(|headers: Headers, body: String| async move {
                axum::Json(serde_json::json!({
                    "auth": header(&headers, "authorization"),
                    "dir": header(&headers, "x-opencode-directory"),
                    "body": body,
                }))
            }),
        )
        .route(
            "/denied",
            get(|| async { (StatusCode::UNAUTHORIZED, r#"{"name":"x"}"#) }),
        )
        .route(
            "/moved",
            get(|| async { (StatusCode::FOUND, [("location", "http://example.test/")]) }),
        )
        .route("/big", get(|| async { "x".repeat(2048) }))
        .route("/empty", post(|| async { StatusCode::NO_CONTENT }));
    let base = serve(app).await;
    let http = Http::new(&base, Some("pw"))
        .unwrap()
        .with_header("x-opencode-directory", "%2Ftmp")
        .unwrap();
    let echoed = http
        .call(Request::post("/echo").json(serde_json::json!({"a": 1})))
        .await
        .unwrap();
    assert_eq!(echoed["auth"], basic_auth_header("pw"));
    assert_eq!(echoed["dir"], "%2Ftmp");
    assert_eq!(echoed["body"], r#"{"a":1}"#);
    let denied = http.call(Request::get("/denied")).await.unwrap_err();
    assert!(denied.is_auth());
    assert_eq!(denied.to_string(), "The OpenCode server answered HTTP 401.");
    assert!(matches!(
        http.call(Request::get("/moved")).await,
        Err(HttpError::Redirect)
    ));
    assert!(matches!(
        http.call(Request::get("/big").max_bytes(1024)).await,
        Err(HttpError::TooLarge)
    ));
    assert_eq!(
        http.call(Request::post("/empty")).await.unwrap(),
        Value::Null
    );
}

#[tokio::test]
async fn event_streams_keep_their_head_and_strict_streams_refuse_other_media() {
    let app = axum::Router::new()
        .route(
            "/event",
            get(|| async {
                (
                    [("content-type", "text/event-stream; charset=utf-8")],
                    "data: {\"type\":\"server.connected\"}\n\n",
                )
            }),
        )
        .route("/plain", get(|| async { "data: {}\n\n" }))
        .route("/gone", get(|| async { StatusCode::SERVICE_UNAVAILABLE }));
    let base = serve(app).await;
    let http = Http::new(&base, None).unwrap();
    let mut stream = http.sse_strict(Request::get("/event")).await.unwrap();
    assert_eq!(stream.status(), 200);
    assert_eq!(stream.content_type(), Some("text/event-stream"));
    let first = stream.next().await.unwrap().unwrap();
    assert_eq!(first.json().unwrap()["type"], "server.connected");
    assert!(stream.next().await.is_none());
    let lenient = http.sse(Request::get("/plain")).await.unwrap();
    assert_eq!(lenient.content_type(), Some("text/plain"));
    assert!(matches!(
        http.sse_strict(Request::get("/plain")).await,
        Err(HttpError::Status { status: 200, .. })
    ));
    assert!(matches!(
        http.sse(Request::get("/gone")).await,
        Err(HttpError::Status { status: 503, .. })
    ));
}

/// A refused connection never reached the server (definite, [HttpError::Connect]); a connection
/// the server dropped after accepting the request may have been acted on ([HttpError::Interrupted]).
#[tokio::test]
async fn refused_and_dropped_connections_are_told_apart() {
    let refused = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = refused.local_addr().unwrap().port();
    drop(refused);
    let http = Http::new(&format!("http://127.0.0.1:{port}"), None).unwrap();
    assert!(matches!(
        http.call(Request::post("/x")).await,
        Err(HttpError::Connect)
    ));

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        if let Ok((mut socket, _)) = listener.accept().await {
            use tokio::io::AsyncReadExt;
            let mut buffer = [0u8; 1024];
            let _ = socket.read(&mut buffer).await;
            drop(socket);
        }
    });
    let http = Http::new(&format!("http://{address}"), None).unwrap();
    let error = http.call(Request::post("/x")).await.unwrap_err();
    assert!(matches!(error, HttpError::Interrupted), "{error:?}");
    assert_eq!(
        error.to_string(),
        "The connection to the OpenCode server was interrupted."
    );
}

#[tokio::test]
async fn pumped_streams_count_silence_from_raw_bytes_and_end_cleanly() {
    use axum::body::Body;
    use axum::response::Response;
    use std::time::Duration;
    let app = axum::Router::new()
        .route(
            "/keepalive",
            get(|| async {
                // A comment every 100 ms keeps a 400 ms silence bound happy; one event after 600 ms.
                let stream = async_stream_like(vec![
                    (0, ": hi\n\n"),
                    (100, ": ping\n\n"),
                    (100, ": ping\n\n"),
                    (100, ": ping\n\n"),
                    (100, ": ping\n\n"),
                    (100, ": ping\n\n"),
                    (100, "data: {\"n\":1}\n\n"),
                ]);
                Response::builder()
                    .header("content-type", "text/event-stream")
                    .body(Body::from_stream(stream))
                    .unwrap()
            }),
        )
        .route(
            "/silent",
            get(|| async {
                let stream =
                    async_stream_like(vec![(0, "data: {\"n\":0}\n\n"), (5_000, "data: {}\n\n")]);
                Response::builder()
                    .header("content-type", "text/event-stream")
                    .body(Body::from_stream(stream))
                    .unwrap()
            }),
        );
    let base = serve(app).await;
    let http = Http::new(&base, None).unwrap();
    let mut alive = http
        .sse_strict(Request::get("/keepalive"))
        .await
        .unwrap()
        .pump(Some(Duration::from_millis(400)));
    let event = alive.next().await.unwrap().unwrap();
    assert_eq!(event.json().unwrap()["n"], 1);
    assert!(alive.next().await.is_none(), "server end is None");

    let mut silent = http
        .sse_strict(Request::get("/silent"))
        .await
        .unwrap()
        .pump(Some(Duration::from_millis(300)));
    assert_eq!(
        silent.next().await.unwrap().unwrap().json().unwrap()["n"],
        0
    );
    assert!(matches!(silent.next().await, Some(Err(HttpError::Timeout))));
    assert!(silent.next().await.is_none(), "nothing follows an error");
}

#[tokio::test]
async fn sse_pump_bounds_queue_and_delivers_all_events_in_order() {
    use axum::body::Body;
    use axum::response::Response;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    let total = 32usize;
    let body: String = (0..total)
        .map(|i| format!("id: shared\ndata: {{\"n\":{i}}}\n\n"))
        .collect();
    let app = axum::Router::new().route(
        "/burst",
        get(move || {
            let body = body.clone();
            async move {
                Response::builder()
                    .header("content-type", "text/event-stream")
                    .body(Body::from(body))
                    .unwrap()
            }
        }),
    );
    let base = serve(app).await;
    let http = Http::new(&base, None).unwrap();
    let mut pumped = http
        .sse_strict(Request::get("/burst"))
        .await
        .unwrap()
        .pump_with_bounds(Some(Duration::from_secs(5)), 2, 1024);

    for i in 0..total {
        let ev = pumped
            .next()
            .await
            .expect("stream event")
            .expect("valid event");
        assert_eq!(ev.json().unwrap()["n"], i);
        assert_eq!(ev.id.as_deref(), Some("shared"));
    }
    assert!(pumped.next().await.is_none());

    // Slow-consumer variable-size test: large events saturate the byte budget well below the
    // count limit (capacity = 256) and still make forward progress without deadlock as drained.
    let emitted = Arc::new(AtomicUsize::new(0));
    let emitted_srv = Arc::clone(&emitted);
    let large_payload = "x".repeat(4096);
    let app2 = axum::Router::new().route(
        "/large-stream",
        get(move || {
            let emitted_srv = Arc::clone(&emitted_srv);
            let large_payload = large_payload.clone();
            async move {
                let stream = futures_util::stream::unfold(0usize, move |idx| {
                    let emitted_srv = Arc::clone(&emitted_srv);
                    let large_payload = large_payload.clone();
                    async move {
                        if idx >= 12 {
                            return None;
                        }
                        emitted_srv.fetch_add(1, Ordering::SeqCst);
                        // Alternating small and large payloads (including > byte budget) prove
                        // byte-bounded backpressure never deadlocks on single oversized events.
                        let chunk = if idx % 2 == 0 {
                            format!("data: {{\"i\":{idx},\"pad\":\"{large_payload}\"}}\n\n")
                        } else {
                            format!("data: {{\"i\":{idx}}}\n\n")
                        };
                        Some((
                            Ok::<_, std::io::Error>(axum::body::Bytes::from(chunk)),
                            idx + 1,
                        ))
                    }
                });
                Response::builder()
                    .header("content-type", "text/event-stream")
                    .body(Body::from_stream(stream))
                    .unwrap()
            }
        }),
    );
    let base2 = serve(app2).await;
    let http2 = Http::new(&base2, None).unwrap();
    // High count cap (256), tight byte cap (2048 B < 4096 B event) proves byte budget saturates
    // under a slow consumer before draining, clamps per-event charge safely without deadlocking,
    // and delivers all 12 events in order as the consumer drains.
    let mut pumped2 = http2
        .sse_strict(Request::get("/large-stream"))
        .await
        .unwrap()
        .pump_with_bounds(Some(Duration::from_secs(5)), 256, 2048);

    // Wait for the background pump task to saturate the byte budget on the first large event.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while pumped2.available_byte_budget() > 0 && tokio::time::Instant::now() < deadline {
        tokio::task::yield_now().await;
    }
    assert_eq!(
        pumped2.available_byte_budget(),
        0,
        "byte budget must saturate while slow consumer holds unread large event"
    );

    for i in 0..12usize {
        let ev = pumped2
            .next()
            .await
            .expect("variable-size event")
            .expect("valid variable-size event");
        assert_eq!(ev.json().unwrap()["i"], i);
    }
    assert!(pumped2.next().await.is_none());
    assert_eq!(pumped2.available_byte_budget(), 2048);
    assert_eq!(emitted.load(Ordering::SeqCst), 12);
}

/// A body stream that yields each chunk after its delay (ms).
fn async_stream_like(
    chunks: Vec<(u64, &'static str)>,
) -> impl futures_util::Stream<Item = Result<axum::body::Bytes, std::io::Error>> {
    futures_util::stream::unfold(chunks.into_iter(), |mut rest| async move {
        let (delay, text) = rest.next()?;
        // discipline-allow: test-fixed-sleep mock server pacing between body chunks; nothing is read back after it
        tokio::time::sleep(std::time::Duration::from_millis(delay)).await;
        Some((Ok(axum::body::Bytes::from_static(text.as_bytes())), rest))
    })
}
