use std::sync::{Arc, Mutex};

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;

use super::*;

fn args(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| (*s).to_owned()).collect()
}

fn env(name: &str) -> Option<OsString> {
    match name {
        AGENT_ENV => Some("Env agent".into()),
        SESSION_ENV => Some("  ".into()),
        _ => None,
    }
}

#[test]
fn a_flag_wins_over_the_environment_and_a_blank_one_counts_as_absent() {
    let here = Path::new("/work");
    let cmd = parse(&args(&["Fix login\nwith a test", "--key=k"]), false).unwrap();
    assert_eq!(
        launch_args(&cmd, &env, here),
        json!({"title": "Fix login", "message": "Fix login\nwith a test", "cwd": "/work",
            "agent": "Env agent", "clientRequestId": "k"})
    );
    let cmd = parse(
        &args(&[
            "Go",
            "--title",
            "T",
            "--agent",
            "Mine",
            "--session",
            "s",
            "--host",
            "studio",
        ]),
        false,
    )
    .unwrap();
    assert_eq!(
        launch_args(&cmd, &env, here),
        json!({"title": "T", "message": "Go", "host": "studio", "agent": "Mine", "sessionKey": "s"}),
        "this machine's folder is not sent to another"
    );
}

#[test]
fn wrong_arguments_are_refused() {
    for list in [
        &[][..],
        &["  "],
        &["a", "b"],
        &["a", "--title"],
        &["a", "--agent="],
        &["a", "--token", "x"],
    ] {
        assert!(parse(&args(list), false).is_err(), "{list:?}");
    }
}

#[tokio::test]
async fn without_a_client_token_nothing_is_sent() {
    let dir = tempfile::tempdir().unwrap();
    let cmd = parse(&args(&["Go"]), false).unwrap();
    let outcome = execute_with_env(dir.path(), &cmd, &|_| None).await;
    assert!(
        matches!(&outcome, CliOutcome::Error { code, .. } if code == "missing_client_token"),
        "{outcome:?}"
    );
}

type Seen = Arc<Mutex<Vec<(HeaderMap, Value)>>>;

async fn serve(status: StatusCode, envelope: Value) -> (u16, Seen) {
    let seen = Seen::default();
    let answer = move |State(seen): State<Seen>, headers: HeaderMap, body: axum::Json<Value>| {
        let text = envelope.to_string();
        async move {
            seen.lock().unwrap().push((headers, body.0));
            let body = json!({"result": {"content": [{"type": "text", "text": text}]}});
            (status, axum::Json(body)).into_response()
        }
    };
    let app = axum::Router::new()
        .route("/mcp", axum::routing::post(answer))
        .with_state(seen.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (port, seen)
}

#[tokio::test]
async fn the_launch_is_sent_as_the_client_and_marked_as_the_command_line() {
    let value = json!({"threadId": "thr_1", "host": "Studio", "job": {"title": "fix/login"}});
    let (port, seen) = serve(StatusCode::OK, json!({"status": "ok", "value": value})).await;
    let outcome = post(port, "secret-token".into(), json!({"title": "T"})).await;
    assert_eq!(outcome, CliOutcome::Applied(value.clone()));
    assert_eq!(
        render(&value).unwrap(),
        "Started thr_1 on Studio in job \"fix/login\""
    );
    let (headers, body) = seen.lock().unwrap()[0].clone();
    assert_eq!(headers["authorization"], "Bearer secret-token");
    assert_eq!(headers[CALLER_TRANSPORT_HEADER], "cli");
    assert_eq!(
        body["params"]["arguments"],
        json!({"path": "thread.launch", "args": {"title": "T"}})
    );
}

#[tokio::test]
async fn a_refusal_keeps_its_reason_and_never_shows_the_token() {
    let refusal = json!({"status": "error", "error": {
        "reason": "capability_denied", "message": "secret-token may not do this"}});
    let (port, _) = serve(StatusCode::OK, refusal).await;
    let CliOutcome::Error { code, message } = post(port, "secret-token".into(), json!({})).await
    else {
        panic!("refused");
    };
    assert_eq!(code, "capability_denied");
    assert!(!message.contains("secret-token"), "{message}");
    let (port, _) = serve(StatusCode::UNAUTHORIZED, json!({})).await;
    let outcome = post(port, "secret-token".into(), json!({})).await;
    assert!(
        matches!(&outcome, CliOutcome::Error { code, .. } if code == "unauthorized"),
        "{outcome:?}"
    );
}
