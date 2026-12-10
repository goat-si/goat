//! Request shapes and validation of the Web API client.

use serde_json::{Map, json};

use super::*;

#[tokio::test]
async fn web_api_rejects_redirect_without_sending_bearer_to_target() {
    use axum::{
        Router,
        http::{HeaderMap, StatusCode},
        response::IntoResponse,
        routing::any,
    };
    use std::sync::atomic::{AtomicUsize, Ordering};

    let target_calls = Arc::new(AtomicUsize::new(0));
    let observed = target_calls.clone();
    let app = Router::new()
        .route(
            "/api/test",
            any(|| async { (StatusCode::FOUND, [("location", "/target")]) }),
        )
        .route(
            "/target",
            any(move |headers: HeaderMap| {
                let observed = observed.clone();
                async move {
                    if headers.contains_key("authorization") {
                        observed.fetch_add(1, Ordering::SeqCst);
                    }
                    (StatusCode::OK, "{\"ok\":true}").into_response()
                }
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let ctx = ApiCtx::new(
        Arc::new(SlackHttp::new(&format!("http://{address}/api")).unwrap()),
        Arc::new(SecretToken::new("test-token".into())),
    );
    let result = ctx.call("test", Map::new(), HttpMethod::Get, None).await;
    assert_eq!(
        target_calls.load(Ordering::SeqCst),
        0,
        "bearer reached redirect target"
    );
    assert!(result.is_err(), "redirect must be an error");
    server.abort();
}

#[test]
fn socket_urls_must_be_wss_on_slack_hosts_without_userinfo() {
    assert!(is_valid_slack_socket_url(
        "wss://wss-primary.slack.com/link/?ticket=1"
    ));
    assert!(is_valid_slack_socket_url("wss://x.slack-msgs.com/link"));
    assert!(is_valid_slack_socket_url("wss://slack.com/"));
    for bad in [
        "ws://wss-primary.slack.com/link",
        "wss://evil.com/link",
        "wss://slack.com.evil.com/",
        "wss://user:pw@wss-primary.slack.com/",
        "wss://.slack.com/",
        "",
        "not a url",
    ] {
        assert!(!is_valid_slack_socket_url(bad), "{bad}");
    }
}

#[test]
fn customize_fields_are_checked_like_the_helper() {
    let ok = Customize {
        username: Some("Builder".into()),
        icon_emoji: Some(":robot_face:".into()),
        icon_url: None,
    };
    assert_eq!(
        Value::Object(ok.fields().unwrap()),
        json!({ "username": "Builder", "icon_emoji": ":robot_face:" })
    );
    let both = Customize {
        username: None,
        icon_url: Some("https://x.io/a.png".into()),
        icon_emoji: Some(":x:".into()),
    };
    assert_eq!(
        both.fields().unwrap_err(),
        SlackError::validation("pass iconUrl or iconEmoji, not both")
    );
    let http = Customize {
        icon_url: Some("http://x.io/a.png".into()),
        ..Customize::default()
    };
    assert_eq!(
        http.fields().unwrap_err(),
        SlackError::validation("iconUrl must be an https URL")
    );
    let long = Customize {
        username: Some("n".repeat(81)),
        ..Customize::default()
    };
    assert_eq!(
        long.fields().unwrap_err(),
        SlackError::validation("username must be at most 80 characters")
    );
}

#[test]
fn ids_timestamps_and_text_are_validated_and_bodies_form_encoded() {
    assert_eq!(
        require_slack_id("channel", Some(&json!("C0AB"))).unwrap(),
        "C0AB"
    );
    assert!(require_slack_id("channel", Some(&json!("c0ab"))).is_err());
    assert_eq!(optional_ts("threadTs", None).unwrap(), None);
    assert!(
        optional_ts("threadTs", Some(&Value::Null)).is_err(),
        "null is present and invalid"
    );
    assert_eq!(
        require_text("text", Some(&json!(" x ")), Some(3)).unwrap(),
        " x "
    );
    assert!(require_text("text", Some(&json!("   ")), None).is_err());
    assert!(
        require_text("text", Some(&json!("😀😀")), Some(3)).is_err(),
        "UTF-16 length"
    );

    let mut body = Map::new();
    body.insert("query".into(), json!("a b&c"));
    body.insert("count".into(), json!(20));
    body.insert("files".into(), json!([{ "id": "F1" }]));
    assert_eq!(
        form_encode(&body),
        "count=20&files=%5B%7B%22id%22%3A%22F1%22%7D%5D&query=a+b%26c"
    );
}

#[test]
fn checked_urls_are_rerouted_only_through_the_test_seam() {
    let mut http = SlackHttp::new("http://127.0.0.1:1/api/").unwrap();
    assert_eq!(http.api_base(), "http://127.0.0.1:1/api");
    let url = "wss://wss-primary.slack.com/link/?ticket=t";
    assert_eq!(http.route(url, true), url);
    http.host_rewrite = Some("http://127.0.0.1:9".into());
    assert_eq!(http.route(url, true), "ws://127.0.0.1:9/link/?ticket=t");
    assert_eq!(
        http.route("https://files.slack.com/a/b", false),
        "http://127.0.0.1:9/a/b"
    );
}

#[tokio::test]
async fn network_errors_never_carry_the_url_they_were_sent_to() {
    let client = reqwest::Client::new();
    let err = client
        .post("http://127.0.0.1:1/upload/v1/abc?sig=SIGNEDSECRET")
        .send()
        .await
        .unwrap_err();
    assert!(
        err.to_string().contains("SIGNEDSECRET"),
        "reqwest names the URL itself"
    );
    let text = net_error(err);
    assert!(!text.contains("SIGNEDSECRET"), "{text}");
    assert!(!text.contains("127.0.0.1:1"), "{text}");
}
