//! Tests for the shared push plumbing (`push_jwt.go`) and the HTTPS client, against in-process loopback gateways.

use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use hyper::Version;

use super::client::{Protocols, PushHttpClient, PushHttpTimeouts};
use super::test_gateway::{Alpn, Gateway, Reply, TestClock, assert_no_secret, responder};
use super::*;
use crate::clock::Clock;
use crate::extensions::push::provider::PUSH_KIND_BOT_REPLY;

impl Clock for TestClock {
    fn now(&self) -> SystemTime {
        self.get()
    }
}

type Mutation = fn(&mut PushMessage);

fn message() -> PushMessage {
    PushMessage {
        kind: PUSH_KIND_BOT_REPLY.into(),
        event_id: "evt-123".into(),
        title: "GOAT".into(),
        body: "A bot replied".into(),
        badge: Some(3),
        ttl: Duration::from_secs(3600),
        collapse_id: "thread-1".into(),
        ..PushMessage::default()
    }
}

#[test]
fn p3d_jwt_segment_is_unpadded_base64url_json_with_go_escapes() {
    #[derive(serde::Serialize)]
    struct S<'a> {
        b: &'a str,
        a: i64,
    }
    let seg = jwt_segment(&S {
        b: "<&>\u{2028}é\n",
        a: 7,
    })
    .unwrap();
    assert!(!seg.contains('=') && !seg.contains('+') && !seg.contains('/'));
    let raw = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(&seg)
        .unwrap();
    assert_eq!(
        String::from_utf8(raw).unwrap(),
        r#"{"b":"\u003c\u0026\u003e\u2028é\n","a":7}"#
    );
}

#[test]
fn p3d_safe_code_passes_only_short_reason_codes() {
    for ok in ["BadDeviceToken", "UNREGISTERED", "invalid_grant", "a"] {
        assert_eq!(safe_code(ok), ok);
    }
    let long = "A".repeat(49);
    let hex_token = "0f1e2d3c4b5a6978".repeat(4);
    for bad in [
        "",
        long.as_str(),
        hex_token.as_str(),
        "dQw4w9WgXcQ:APA91b",
        "has space",
        "Requested entity was not found.",
    ] {
        assert_eq!(safe_code(bad), "unknown", "{bad}");
    }
    assert_eq!(safe_code(&"A".repeat(48)).len(), 48);
}

#[test]
fn p3d_base_url_accepts_https_and_trims_trailing_slashes() {
    let def = "https://api.push.apple.com";
    assert_eq!(base_url("x", "", def).unwrap(), def);
    assert_eq!(
        base_url("x", "https://127.0.0.1:8443/prod/", def).unwrap(),
        "https://127.0.0.1:8443/prod"
    );
    assert_eq!(
        base_url("x", "https://[::1]:8443//", def).unwrap(),
        "https://[::1]:8443"
    );
    for bad in [
        "http://api.push.apple.com",
        "https://user:pw@example.com",
        "https://user@example.com",
        "https://example.com?x=1",
        "https://example.com/?",
        "https://example.com#frag",
        "https:example.com",
        "https://",
        "ftp://example.com",
        "not a url",
        "wss://example.com",
    ] {
        let err = base_url("apns: production URL", bad, def).unwrap_err();
        assert_eq!(
            err.to_string(),
            "apns: production URL must be an https URL without credentials, query or fragment",
            "{bad}"
        );
        assert_no_secret(&err.to_string(), &["pw@", "example.com"]);
    }
}

#[test]
fn p3d_read_bounded_file_uses_go_texts() {
    let dir = tempfile::tempdir().unwrap();
    let good = dir.path().join("key.p8");
    std::fs::write(&good, b"0123456789abcdef").unwrap();
    assert_eq!(
        &**read_bounded_file(&good, 16).unwrap(),
        b"0123456789abcdef"
    );

    let err = read_bounded_file(&good, 15).unwrap_err().to_string();
    assert_eq!(err, format!("{} is larger than 15 bytes", good.display()));
    assert_no_secret(&err, &["0123456789abcdef"]);

    let empty = dir.path().join("empty");
    std::fs::write(&empty, b"").unwrap();
    assert_eq!(
        read_bounded_file(&empty, 16).unwrap_err().to_string(),
        format!("{} is empty", empty.display())
    );

    let missing = dir.path().join("missing.p8");
    #[cfg(unix)]
    let want_missing = format!("open {}: no such file or directory", missing.display());
    #[cfg(not(unix))]
    let want_missing = format!(
        "open {}: {}",
        missing.display(),
        go_io_text(&std::fs::File::open(&missing).unwrap_err())
    );
    let missing_err = read_bounded_file(&missing, 16).unwrap_err().to_string();
    assert_eq!(missing_err, want_missing);
    assert!(!missing_err.contains("(os error "), "{missing_err}");

    #[cfg(target_os = "linux")]
    assert_eq!(
        read_bounded_file(dir.path(), 16).unwrap_err().to_string(),
        format!("read {}: is a directory", dir.path().display())
    );
}

#[test]
fn p3d_validate_message_names_the_field_never_the_value() {
    assert_eq!(validate_message(&message()), Ok(()));
    let cases: Vec<(Mutation, &str)> = vec![
        (|m| m.kind = "other".into(), "unknown push kind"),
        (
            |m| {
                m.kind = PUSH_KIND_DISMISS.into();
                m.thread_id.clear();
            },
            "dismiss needs a thread id",
        ),
        (|m| m.event_id = "e".repeat(257), "event id too long"),
        (|m| m.title = "t".repeat(1025), "alert text too long"),
        (|m| m.body = "b".repeat(5000), "alert text too long"),
        (|m| m.ttl = Duration::ZERO, "ttl must be positive"),
        (|m| m.badge = Some(-1), "badge out of range"),
        (|m| m.badge = Some(1_000_001), "badge out of range"),
        (
            |m| m.collapse_id = "c".repeat(65),
            "collapse id longer than 64 bytes",
        ),
    ];
    for (mutate, want) in cases {
        let mut m = message();
        mutate(&mut m);
        assert_eq!(validate_message(&m), Err(want));
    }
    let mut edge = message();
    edge.event_id = "e".repeat(256);
    edge.title = "t".repeat(1024);
    edge.badge = Some(1_000_000);
    edge.collapse_id = "c".repeat(64);
    edge.ttl = Duration::from_nanos(1);
    assert_eq!(validate_message(&edge), Ok(()));
    let mut dismiss = message();
    dismiss.kind = PUSH_KIND_DISMISS.into();
    dismiss.thread_id = "thread-1".into();
    assert_eq!(validate_message(&dismiss), Ok(()));
}

#[test]
fn p3d_ttl_seconds_rounds_up_to_at_least_one() {
    assert_eq!(ttl_seconds(Duration::from_millis(1500)), 2);
    assert_eq!(ttl_seconds(Duration::from_nanos(1)), 1);
    assert_eq!(ttl_seconds(Duration::ZERO), 1);
    assert_eq!(ttl_seconds(Duration::from_secs(3600)), 3600);
    assert_eq!(ttl_seconds(Duration::MAX), u64::MAX);
}

#[test]
fn p3d_dismiss_collapse_id_fits_64_bytes() {
    assert_eq!(dismiss_collapse_id("thread-1"), "goat-dismiss:thread-1");
    let fits = "t".repeat(51);
    assert_eq!(dismiss_collapse_id(&fits), format!("goat-dismiss:{fits}"));
    let long = "t".repeat(52);
    let got = dismiss_collapse_id(&long);
    assert_eq!(got.len(), "goat-dismiss:".len() + 32);
    assert!(got.starts_with("goat-dismiss:") && !got.contains(&long));
}

#[test]
fn p3d_unix_seconds_floor_and_never_panic() {
    let t = UNIX_EPOCH + Duration::from_millis(1_800_000_000_900);
    assert_eq!(unix_seconds(t), 1_800_000_000);
    assert_eq!(
        unix_seconds_after(t, Duration::from_millis(200)),
        1_800_000_001
    );
    let before = UNIX_EPOCH - Duration::from_millis(1500);
    assert_eq!(unix_seconds(before), -2);
    assert_eq!(unix_seconds_after(t, Duration::MAX), i64::MAX);
}

#[test]
fn p3d_request_error_redacts_every_secret() {
    let err = request_error(
        "apns",
        &"tls failure near SECRET-TOKEN and JWT.PART",
        &["SECRET-TOKEN", "JWT.PART", ""],
    );
    assert_eq!(
        err.to_string(),
        "apns: request failed: tls failure near [redacted] and [redacted]"
    );
}

#[test]
fn p3d_delivery_maps_onto_the_provider_result() {
    assert_eq!(
        Delivery::Delivered.into_result(),
        Ok(PushOutcome::Delivered)
    );
    assert_eq!(
        Delivery::gone("apns: status 410 Unregistered").into_result(),
        Ok(PushOutcome::TokenGone)
    );
    let failed = Delivery::failed("apns: status 500 unknown");
    assert_eq!(failed.outcome(), PushOutcome::Failed);
    assert_eq!(
        failed.into_result(),
        Err(PushProviderError("apns: status 500 unknown".into()))
    );
}

#[test]
fn p3d_go_object_matches_fields_like_encoding_json() {
    assert!(go_object(b"null").unwrap().is_empty());
    assert!(go_object(b"[]").is_err());
    assert!(go_object(b"{not json").is_err());
    let obj = go_object(br#"{"Reason":"BadTopic","n":1}"#).unwrap();
    assert_eq!(go_string_field(&obj, "reason"), Ok("BadTopic".into()));
    assert_eq!(go_string_field(&obj, "missing"), Ok(String::new()));
    assert_eq!(go_string_field(&obj, "n"), Err(()));
}

// ---- the HTTPS client ----

fn client_for(gw: &Gateway) -> PushHttpClient {
    PushHttpClient::with_roots(gw.roots.clone())
}

#[test]
fn p3d_client_default_timeouts_match_go() {
    // pushDefaultHTTPClient: 10 s dial, 10 s TLS handshake, 20 s response headers, 30 s overall, 90 s idle.
    let t = PushHttpClient::new().timeouts();
    assert_eq!(
        t,
        PushHttpTimeouts {
            dial: Duration::from_secs(10),
            tls_handshake: Duration::from_secs(10),
            response_header: Duration::from_secs(20),
            total: Duration::from_secs(30),
            idle_conn: Duration::from_secs(90),
        }
    );
}

#[tokio::test]
async fn p3d_client_posts_over_http2_and_reuses_one_connection() {
    let gw = Gateway::start(
        Alpn::H2,
        responder(|_, n| Reply::body(200, format!("answer {n}"))),
    )
    .await;
    let c = client_for(&gw);
    let url = format!("{}/prod/3/device/abc", gw.url);
    let resp = c
        .post(
            Protocols::Http2Only,
            &url,
            &[("apns-topic", "si.goat.app")],
            b"{}".to_vec(),
        )
        .await
        .unwrap();
    assert_eq!((resp.status, resp.body.as_slice()), (200, &b"answer 0"[..]));
    let mut joins = Vec::new();
    for _ in 0..8 {
        let c = c.clone();
        let url = url.clone();
        joins.push(tokio::spawn(async move {
            c.post(Protocols::Http2Only, &url, &[], b"{}".to_vec())
                .await
                .map(|r| r.status)
        }));
    }
    for j in joins {
        assert_eq!(j.await.unwrap().unwrap(), 200);
    }
    let seen = gw.seen();
    assert_eq!(seen.len(), 9);
    let first = &seen[0];
    assert_eq!(first.version, Version::HTTP_2);
    assert_eq!(first.method, "POST");
    assert_eq!(first.path, "/prod/3/device/abc");
    assert_eq!(first.header("apns-topic"), "si.goat.app");
    assert_eq!(first.body, b"{}");
    assert_eq!(gw.connections(), 1, "HTTP/2 requests share one connection");
}

#[tokio::test]
async fn p3d_client_refuses_a_gateway_without_h2_when_http2_is_required() {
    // A server that selects no protocol: the TLS session completes, the client refuses to speak HTTP/1.1.
    let silent = Gateway::start(Alpn::None, responder(|_, _| Reply::status(200))).await;
    let err = client_for(&silent)
        .post(
            Protocols::Http2Only,
            &format!("{}/3/device/abc", silent.url),
            &[],
            Vec::new(),
        )
        .await
        .err()
        .expect("a gateway without h2 refused");
    assert_eq!(
        err.to_string(),
        "server did not negotiate HTTP/2 (ALPN h2), which this gateway requires"
    );
    assert_eq!(silent.seen().len(), 0);
    // A server that offers only http/1.1 ends the handshake itself (rustls: no_application_protocol).
    let h1 = Gateway::start(Alpn::Http1, responder(|_, _| Reply::status(200))).await;
    let err = client_for(&h1)
        .post(
            Protocols::Http2Only,
            &format!("{}/3/device/abc", h1.url),
            &[],
            Vec::new(),
        )
        .await
        .err()
        .expect("an http/1.1-only gateway refused");
    assert!(err.to_string().starts_with("tls: "), "{err}");
    assert_eq!(h1.seen().len(), 0);
    // Without ALPN, a client that allows HTTP/1.1 uses it.
    let resp = client_for(&silent)
        .post(
            Protocols::Http2OrHttp1,
            &format!("{}/token", silent.url),
            &[],
            Vec::new(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status, 200);
    assert_eq!(silent.seen()[0].version, Version::HTTP_11);
}

#[tokio::test]
async fn p3d_client_falls_back_to_http1_and_keeps_the_connection() {
    let gw = Gateway::start(Alpn::Http1, responder(|_, _| Reply::body(200, "ok"))).await;
    let c = client_for(&gw);
    for _ in 0..3 {
        let resp = c
            .post(
                Protocols::Http2OrHttp1,
                &format!("{}/token", gw.url),
                &[("content-type", "application/x-www-form-urlencoded")],
                b"a=b".to_vec(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status, 200);
    }
    let seen = gw.seen();
    assert_eq!(seen.len(), 3);
    assert_eq!(seen[0].version, Version::HTTP_11);
    assert_eq!(seen[0].body, b"a=b");
    assert_eq!(
        seen[0].header("host"),
        gw.url.trim_start_matches("https://")
    );
    assert_eq!(gw.connections(), 1, "an idle HTTP/1.1 connection is reused");
}

#[tokio::test]
async fn p3d_client_never_follows_redirects() {
    let target = Gateway::counting().await;
    let location = format!("{}/3/device/abc", target.url);
    let gw = Gateway::start(
        Alpn::Both,
        responder(move |_, _| Reply::status(302).header("location", &location)),
    )
    .await;
    for protocols in [Protocols::Http2Only, Protocols::Http2OrHttp1] {
        let resp = client_for(&gw)
            .post(
                protocols,
                &format!("{}/3/device/abc", gw.url),
                &[],
                Vec::new(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status, 302);
    }
    assert_eq!(target.seen().len(), 0, "the redirect target got a request");
}

#[tokio::test]
async fn p3d_client_parses_8_kib_and_drains_at_most_64_kib_more() {
    let gw = Gateway::start(
        Alpn::Http1,
        responder(|s, _| {
            let size = if s.path == "/small" {
                20 << 10
            } else {
                100 << 10
            };
            Reply::body(500, vec![b'x'; size])
        }),
    )
    .await;
    let c = client_for(&gw);
    let post = |path: &'static str| {
        let c = c.clone();
        let url = format!("{}{path}", gw.url);
        async move {
            c.post(Protocols::Http2OrHttp1, &url, &[], Vec::new())
                .await
                .unwrap()
        }
    };
    let small = post("/small").await;
    assert_eq!((small.status, small.body.len()), (500, PUSH_RESP_LIMIT));
    post("/small").await;
    assert_eq!(gw.connections(), 1, "a drained answer keeps its connection");
    let big = post("/big").await;
    assert_eq!(big.body.len(), PUSH_RESP_LIMIT);
    post("/small").await;
    assert_eq!(
        gw.connections(),
        2,
        "an answer past 8 + 64 KiB is not drained and its connection is dropped"
    );
}

#[tokio::test]
async fn p3d_client_verifies_the_gateway_certificate() {
    let gw = Gateway::start(Alpn::Both, responder(|_, _| Reply::status(200))).await;
    // Mozilla's roots do not include the test certificate.
    let err = PushHttpClient::new()
        .post(
            Protocols::Http2OrHttp1,
            &format!("{}/x", gw.url),
            &[],
            Vec::new(),
        )
        .await
        .err()
        .expect("untrusted certificate refused");
    assert!(err.to_string().contains("tls"), "{err}");
    assert_eq!(gw.seen().len(), 0);
}

#[tokio::test]
async fn p3d_client_times_out_awaiting_response_headers() {
    let gw = Gateway::start(
        Alpn::H2,
        responder(|_, _| Reply::status(200).delayed(Duration::from_secs(5))),
    )
    .await;
    let timeouts = PushHttpTimeouts {
        response_header: Duration::from_millis(200),
        ..PushHttpTimeouts::default()
    };
    let c = PushHttpClient::with_roots_and_timeouts(gw.roots.clone(), timeouts);
    let started = std::time::Instant::now();
    let err = c
        .post(
            Protocols::Http2Only,
            &format!("{}/3/device/abc", gw.url),
            &[],
            Vec::new(),
        )
        .await
        .err()
        .expect("timed out");
    assert_eq!(err.to_string(), "timeout awaiting response headers");
    assert!(started.elapsed() < Duration::from_secs(3));
}

#[tokio::test]
async fn p3d_client_transport_errors_name_the_host_never_the_path() {
    let gw = Gateway::start(Alpn::H2, responder(|_, _| Reply::status(200))).await;
    let c = client_for(&gw);
    let url = format!("{}/3/device/SECRET0TOKEN", gw.url);
    assert_eq!(
        c.post(Protocols::Http2Only, &url, &[], Vec::new())
            .await
            .unwrap()
            .status,
        200
    );
    gw.close();
    // The pooled connection is gone or going; the client must notice, redial and report the refusal.
    let mut last = String::new();
    for _ in 0..50 {
        match c.post(Protocols::Http2Only, &url, &[], Vec::new()).await {
            Ok(_) => tokio::time::sleep(Duration::from_millis(20)).await,
            Err(e) => {
                last = e.to_string();
                break;
            }
        }
    }
    assert!(!last.is_empty(), "a closed gateway kept answering");
    assert_no_secret(&last, &["SECRET0TOKEN", "/3/device/"]);
}

#[tokio::test]
async fn p3d_client_rejects_header_values_it_cannot_send() {
    let gw = Gateway::start(Alpn::H2, responder(|_, _| Reply::status(200))).await;
    let err = client_for(&gw)
        .post(
            Protocols::Http2Only,
            &format!("{}/x", gw.url),
            &[("authorization", "bearer a\nb")],
            Vec::new(),
        )
        .await
        .err()
        .expect("refused");
    assert_eq!(err.to_string(), "invalid authorization header value");
    assert_eq!(gw.seen().len(), 0);
}

#[test]
fn p3d_test_clock_starts_where_go_starts() {
    let c: Arc<TestClock> = TestClock::new();
    assert_eq!(unix_seconds(Clock::now(&*c)), 1_800_000_000);
}

/// P2-11: a request gives its HTTP/1.1 connection back to the pool without waiting for another request's dial. While a
/// second request is stuck in its TLS handshake, the first one, answered, returns within its own total timeout, and
/// its connection is reused afterwards.
#[tokio::test]
async fn p3d_client_returns_a_connection_without_waiting_for_a_dial() {
    let (answering_tx, mut answering) = tokio::sync::mpsc::unbounded_channel();
    let gw = Gateway::start(
        Alpn::Http1,
        responder(move |_, n| {
            let _ = answering_tx.send(());
            let r = Reply::body(200, "ok");
            if n == 0 {
                r.delayed(Duration::from_millis(300))
            } else {
                r
            }
        }),
    )
    .await;
    let timeouts = PushHttpTimeouts {
        total: Duration::from_secs(2),
        ..PushHttpTimeouts::default()
    };
    let c = PushHttpClient::with_roots_and_timeouts(gw.roots.clone(), timeouts);
    let url = format!("{}/token", gw.url);
    let post = |c: PushHttpClient, url: String| async move {
        let started = std::time::Instant::now();
        let r = c
            .post(Protocols::Http2OrHttp1, &url, &[], b"a=b".to_vec())
            .await;
        (
            r.map(|r| r.status).map_err(|e| e.to_string()),
            started.elapsed(),
        )
    };
    let first = tokio::spawn(post(c.clone(), url.clone()));
    tokio::time::timeout(Duration::from_secs(5), answering.recv())
        .await
        .expect("the gateway did not see the first request");
    gw.stall_new_connections();
    let second = tokio::spawn(post(c.clone(), url.clone()));
    crate::extensions::push::service::testutil::wait_for(
        "the second dial reaches the gateway",
        || gw.connections() == 2,
    )
    .await;

    let (status, elapsed) = first.await.unwrap();
    assert_eq!(status, Ok(200));
    assert!(
        elapsed < timeouts.total,
        "the answered request took {elapsed:?}, past its total timeout"
    );
    let (status, _) = second.await.unwrap();
    assert_eq!(status, Err("client timeout exceeded".to_string()));
    let (status, _) = post(c, url).await;
    assert_eq!(status, Ok(200));
    assert_eq!(gw.connections(), 2, "the first connection was not pooled");
}
