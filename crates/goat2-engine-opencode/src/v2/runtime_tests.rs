//! Port of `apps/engine-helper/test/opencode2-runtime.test.ts` against the axum mock and a fake
//! owned server ([super::super::test_support]); the owned-process cases with a fake `opencode`
//! script are in `runtime_owned_tests.rs`.

use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};

use serde_json::json;

use super::{
    ACTIVE, CLOSED, EXITED, NOT_ACCEPTED, Options, Runtime, START_FAILED, STOPPED, STREAM_ENDED,
    STREAM_FAILED, Startup, classify, connect, connect_with,
};
use crate::{
    runtime::http::basic_auth_header,
    seam::ExternalServer,
    v2::test_support::{FakeServer, Mock, PASSWORD, Started, launcher},
};

fn owned_options() -> Options {
    Options {
        cwd: PathBuf::from("/tmp"),
        launch: Some(
            goat2_engine_api::LaunchSpec {
                binary: Some("fake".into()),
                args: vec!["--example".into()],
                env: Default::default(),
            }
            .into(),
        ),
        external: None,
        skill_dirs: vec![],
        session: true,
    }
}

struct Owned {
    mock: Mock,
    server: Arc<FakeServer>,
    started: Arc<Mutex<Vec<Started>>>,
}

/// A mock that accepts the launcher's generated password, behind a fake owned server.
async fn owned() -> Owned {
    let mock = Mock::start(axum::Router::new()).await;
    mock.state.lock().unwrap().password = None;
    let server = FakeServer::new(&mock.url, "");
    Owned {
        mock,
        server,
        started: Arc::new(Mutex::new(Vec::new())),
    }
}

impl Owned {
    fn startup(&self) -> Startup {
        Startup {
            launcher: Some(launcher(self.server.clone(), self.started.clone())),
            ..Startup::default()
        }
    }

    async fn start(&self) -> Result<Runtime, String> {
        connect_with(owned_options(), classify, self.startup()).await
    }

    /// Start with the first subscription held, release it once it arrived, and return the runtime.
    async fn started(&self) -> Runtime {
        let release = self.mock.hold_next();
        let (runtime, ()) = tokio::join!(self.start(), async {
            self.mock.requested.notified().await;
            let _ = release.send(());
        });
        runtime.unwrap()
    }
}

#[tokio::test]
async fn accepts_exactly_one_authenticated_stream_and_preserves_an_immediate_event() {
    let fixture = owned().await;
    fixture.mock.state.lock().unwrap().early_event = true;
    let release = fixture.mock.hold_next();
    let pending = fixture.start();
    tokio::pin!(pending);
    tokio::select! {
        _ = &mut pending => panic!("started before the subscription was accepted"),
        _ = fixture.mock.requested.notified() => {}
    }
    assert_eq!(fixture.mock.requests(), ["/api/info", "/api/event"]);
    let password = fixture.started.lock().unwrap()[0].password.clone();
    assert_eq!(password.len(), 43);
    let authorization = basic_auth_header(&password);
    assert_eq!(
        fixture.mock.state.lock().unwrap().authorizations,
        [authorization.clone(), authorization]
    );
    release.send(()).unwrap();
    let mut runtime = pending.await.unwrap();
    assert_eq!(runtime.version, "2.0.28");
    assert_eq!(runtime.next_value().await.unwrap()["id"], "evt-1");
    let secrets = runtime.redaction_secrets();
    assert!(secrets.contains(&password), "the password is redacted");
    let failure = runtime.failure();
    runtime.close().await;
    runtime.close().await;
    assert_eq!(failure.wait().await, None);
    assert_eq!(fixture.server.closes(), 1);
    assert!(
        fixture.mock.wait_cancelled(1).await,
        "the stream was cancelled"
    );
    assert_eq!(fixture.mock.requests(), ["/api/info", "/api/event"]);
    let started = fixture.started.lock().unwrap()[0].clone();
    assert_eq!(started.cwd, PathBuf::from("/tmp"));
    assert_eq!(started.launch.unwrap().args, ["--example"]);
}

#[tokio::test]
async fn rejects_http_failure_and_incorrect_sse_content_type_and_closes_the_owner() {
    for scenario in ["unauthorized", "bad-type", "wrong-status"] {
        let fixture = owned().await;
        {
            let mut state = fixture.mock.state.lock().unwrap();
            match scenario {
                "unauthorized" => state.event_status = 401,
                "bad-type" => state.event_type = "application/json".into(),
                _ => state.event_status = 201,
            }
        }
        let error = fixture.start().await.unwrap_err();
        assert!(error.contains("OpenCode 2"), "{scenario}: {error}");
        assert_eq!(fixture.server.closes(), 1, "{scenario}");
        assert_eq!(fixture.mock.event_requests(), 1, "{scenario}");
    }
}

#[tokio::test]
async fn rejects_unauthorized_and_mismatched_server_info_without_exposing_credentials() {
    for scenario in ["unauthorized", "version"] {
        let fixture = owned().await;
        {
            let mut state = fixture.mock.state.lock().unwrap();
            if scenario == "unauthorized" {
                state.info_status = 401;
            } else {
                state.version = "1.2.3".into();
            }
        }
        let error = fixture.start().await.unwrap_err();
        let password = fixture.started.lock().unwrap()[0].password.clone();
        assert!(!error.contains(&password), "{scenario}");
        assert_eq!(error, START_FAILED, "{scenario}");
        assert_eq!(fixture.server.closes(), 1, "{scenario}");
        assert_eq!(fixture.mock.requests(), ["/api/info"], "{scenario}");
    }
}

#[tokio::test]
async fn an_info_answer_with_text_around_the_version_or_the_wrong_media_type_is_refused() {
    let fixture = owned().await;
    fixture.mock.state.lock().unwrap().version = "opencode 2.2.5".into();
    assert_eq!(fixture.start().await.unwrap_err(), START_FAILED);
    let created = axum::Router::new().route(
        "/api/info",
        axum::routing::get(|| async {
            (
                axum::http::StatusCode::CREATED,
                axum::Json(json!({"version":"2.0.28"})),
            )
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let task = tokio::spawn(async move { axum::serve(listener, created).await.unwrap() });
    let external = Options {
        external: Some(ExternalServer {
            url: format!("http://{address}"),
            password: String::new(),
        }),
        ..owned_options()
    };
    assert_eq!(connect(external, classify).await.unwrap_err(), START_FAILED);
    task.abort();
}

#[tokio::test]
async fn cancellation_and_process_exit_while_acceptance_is_held_clean_up() {
    for scenario in ["cancel", "exit"] {
        let fixture = owned().await;
        let _release = fixture.mock.hold_next();
        let (cancel, token) = tokio::sync::watch::channel(false);
        let startup = Startup {
            cancel: Some(token),
            ..fixture.startup()
        };
        let (result, ()) = tokio::join!(connect_with(owned_options(), classify, startup), async {
            fixture.mock.requested.notified().await;
            if scenario == "cancel" {
                cancel.send_replace(true);
            } else {
                fixture.server.exit();
            }
        });
        let error = result.unwrap_err();
        assert!(error.contains("OpenCode 2"), "{scenario}: {error}");
        if scenario == "exit" {
            assert_eq!(error, EXITED);
        }
        assert_eq!(fixture.server.closes(), 1, "{scenario}");
    }
}

#[tokio::test]
async fn the_startup_deadline_aborts_an_unaccepted_stream() {
    let fixture = owned().await;
    let _release = fixture.mock.hold_next();
    let startup = Startup {
        timeout: Duration::from_millis(500),
        ..fixture.startup()
    };
    let error = connect_with(owned_options(), classify, startup)
        .await
        .unwrap_err();
    assert_eq!(error, START_FAILED);
    assert_eq!(fixture.server.closes(), 1);
}

#[tokio::test]
async fn process_loss_and_stream_eof_surface_as_failures_after_startup() {
    for scenario in ["exit", "eof"] {
        let fixture = owned().await;
        let mut runtime = fixture.started().await;
        if scenario == "exit" {
            fixture.server.exit();
            assert_eq!(runtime.failure().wait().await, Some(EXITED));
        } else {
            fixture.mock.end(0);
        }
        let error = runtime.next().await.unwrap_err();
        assert!(error.contains("OpenCode 2"), "{scenario}: {error}");
        if scenario == "eof" {
            assert_eq!(error, STREAM_ENDED);
        }
        runtime.close().await;
        assert_eq!(fixture.server.closes(), 1, "{scenario}");
    }
}

#[tokio::test]
async fn malformed_stream_data_fails_visibly() {
    let fixture = owned().await;
    let mut runtime = fixture.started().await;
    fixture.mock.push(0, b"data: {bad json}\n\n");
    assert_eq!(runtime.next().await.unwrap_err(), STREAM_FAILED);
    runtime.close().await;
}

#[tokio::test]
async fn events_without_data_are_skipped() {
    let fixture = owned().await;
    let mut runtime = fixture.started().await;
    fixture.mock.push(
        0,
        b"event: ping\n\ndata:\n\n: comment\n\ndata: {\"id\":\"e2\"}\n\n",
    );
    assert_eq!(runtime.next_value().await.unwrap(), json!({"id":"e2"}));
    runtime.close().await;
}

#[tokio::test]
async fn reconnect_accepts_a_single_new_stream_after_eof_and_preserves_its_early_event() {
    let fixture = owned().await;
    let mut runtime = fixture.started().await;
    assert_eq!(runtime.reconnect().await.unwrap_err(), ACTIVE);
    fixture.mock.end(0);
    assert_eq!(runtime.next().await.unwrap_err(), STREAM_ENDED);
    let release = fixture.mock.hold_next();
    fixture.mock.state.lock().unwrap().early_event = true;
    {
        // A second reconnect cannot overlap this one: it needs the same &mut Runtime.
        let reopening = runtime.reconnect();
        tokio::pin!(reopening);
        tokio::select! {
            _ = &mut reopening => panic!("accepted before the subscription answered"),
            _ = fixture.mock.requested.notified() => {}
        }
        assert_eq!(fixture.mock.event_requests(), 2);
        assert_eq!(fixture.server.closes(), 0);
        release.send(()).unwrap();
        reopening.await.unwrap();
    }
    assert_eq!(runtime.next_value().await.unwrap()["id"], "evt-1");
    let authorizations = fixture.mock.state.lock().unwrap().authorizations.clone();
    assert_eq!(authorizations[2], authorizations[0]);
    fixture.server.exit();
    assert_eq!(runtime.failure().wait().await, Some(EXITED));
    assert_eq!(runtime.reconnect().await.unwrap_err(), EXITED);
    runtime.close().await;
}

#[tokio::test]
async fn a_failed_reconnection_leaves_the_owner_alive_and_permits_a_later_retry() {
    let fixture = owned().await;
    let mut runtime = fixture.started().await;
    fixture.mock.push(0, b"data: {bad json}\n\n");
    assert_eq!(runtime.next().await.unwrap_err(), STREAM_FAILED);
    fixture.mock.state.lock().unwrap().event_status = 401;
    assert_eq!(runtime.reconnect().await.unwrap_err(), NOT_ACCEPTED);
    assert_eq!(fixture.server.closes(), 0);
    fixture.mock.state.lock().unwrap().event_status = 200;
    runtime.reconnect().await.unwrap();
    assert_eq!(fixture.mock.event_requests(), 3);
    runtime.close().await;
}

#[tokio::test]
async fn shutdown_and_process_exit_win_races_with_a_pending_reconnection() {
    for scenario in ["shutdown", "exit"] {
        let fixture = owned().await;
        let mut runtime = fixture.started().await;
        fixture.mock.end(0);
        assert_eq!(runtime.next().await.unwrap_err(), STREAM_ENDED);
        let _release = fixture.mock.hold_next();
        let closer = runtime.closer();
        let failure = runtime.failure();
        let (reopened, ()) = tokio::join!(runtime.reconnect(), async {
            fixture.mock.requested.notified().await;
            if scenario == "shutdown" {
                closer.close().await;
            } else {
                fixture.server.exit();
            }
        });
        let error = reopened.unwrap_err();
        assert!(error.contains("OpenCode 2"), "{scenario}: {error}");
        if scenario == "exit" {
            assert_eq!(failure.wait().await, Some(EXITED));
        }
        let again = runtime.reconnect().await.unwrap_err();
        assert!(again == CLOSED || again == EXITED, "{scenario}: {again}");
        runtime.close().await;
        assert_eq!(fixture.server.closes(), 1, "{scenario}");
    }
}

#[tokio::test]
async fn a_consumer_stopped_stream_cannot_be_overlapped_by_a_replacement() {
    let fixture = owned().await;
    fixture.mock.state.lock().unwrap().early_event = true;
    let mut runtime = fixture.started().await;
    runtime.next().await.unwrap();
    runtime.stop_events();
    assert_eq!(runtime.reconnect().await.unwrap_err(), STOPPED);
    assert_eq!(fixture.mock.event_requests(), 1);
    runtime.close().await;
}

#[tokio::test]
async fn the_reconnection_acceptance_deadline_leaves_the_process_owned_and_available() {
    let fixture = owned().await;
    let mut runtime = fixture.started().await;
    fixture.mock.end(0);
    assert_eq!(runtime.next().await.unwrap_err(), STREAM_ENDED);
    let _release = fixture.mock.hold_next();
    let error = runtime
        .reconnect_with(Duration::from_millis(500), None)
        .await
        .unwrap_err();
    assert!(error.contains("subscription"), "{error}");
    assert_eq!(fixture.server.closes(), 0);
    runtime.close().await;
}

#[tokio::test]
async fn a_silent_stream_times_out_and_can_be_reconnected() {
    let fixture = owned().await;
    let mut runtime = fixture.started().await;
    // Paused time advances to the silence bound once nothing else can run.
    tokio::time::pause();
    assert_eq!(runtime.next().await.unwrap_err(), STREAM_FAILED);
    tokio::time::resume();
    runtime.reconnect().await.unwrap();
    assert!(runtime.streaming());
    runtime.close().await;
}

#[tokio::test]
async fn keepalive_bytes_renew_the_silence_deadline() {
    let fixture = owned().await;
    let runtime = fixture.started().await;
    tokio::time::pause();
    let reading = tokio::spawn(async move {
        let mut runtime = runtime;
        let result = runtime.next().await;
        (runtime, result)
    });
    let settle = || async {
        for _ in 0..20 {
            tokio::task::yield_now().await;
        }
    };
    settle().await;
    tokio::time::advance(Duration::from_secs(30)).await;
    fixture.mock.push(0, b": keepalive\n\n");
    settle().await;
    tokio::time::advance(Duration::from_secs(30)).await;
    settle().await;
    if reading.is_finished() {
        let (_, result) = reading.await.unwrap();
        panic!("finished early: {result:?}");
    }
    tokio::time::advance(Duration::from_secs(15)).await;
    settle().await;
    let (mut runtime, result) = reading.await.unwrap();
    assert_eq!(result.unwrap_err(), STREAM_FAILED);
    tokio::time::resume();
    runtime.close().await;
}

#[tokio::test]
async fn an_external_server_authenticates_and_is_never_closed() {
    let mock = Mock::start(axum::Router::new()).await;
    let options = Options {
        external: Some(ExternalServer {
            url: format!(" {} ", mock.url),
            password: PASSWORD.into(),
        }),
        ..owned_options()
    };
    let mut runtime = connect(options, classify).await.unwrap();
    assert!(runtime.server.is_external());
    assert_eq!(runtime.process_group_id(), None);
    assert_eq!(
        mock.state.lock().unwrap().authorizations[0],
        basic_auth_header(PASSWORD)
    );
    runtime.close().await;
    let wrong = Options {
        external: Some(ExternalServer {
            url: mock.url.clone(),
            password: "wrong".into(),
        }),
        ..owned_options()
    };
    assert_eq!(connect(wrong, classify).await.unwrap_err(), START_FAILED);
    let invalid = Options {
        external: Some(ExternalServer {
            url: "ftp://example.test".into(),
            password: String::new(),
        }),
        ..owned_options()
    };
    assert_eq!(connect(invalid, classify).await.unwrap_err(), START_FAILED);
}

#[tokio::test]
async fn fetch_server_sends_authenticated_gets_and_refuses_redirects() {
    let extra = axum::Router::new()
        .route(
            "/api/echo",
            axum::routing::get(|headers: axum::http::HeaderMap| async move {
                let auth = headers
                    .get("authorization")
                    .and_then(|value| value.to_str().ok())
                    .unwrap_or_default()
                    .to_owned();
                axum::Json(json!({"auth": auth}))
            }),
        )
        .route(
            "/api/moved",
            axum::routing::get(|| async { axum::response::Redirect::temporary("/api/echo") }),
        );
    let mock = Mock::start(extra).await;
    let options = Options {
        external: Some(ExternalServer {
            url: mock.url.clone(),
            password: PASSWORD.into(),
        }),
        ..owned_options()
    };
    let mut runtime = connect(options, classify).await.unwrap();
    let reply = runtime
        .fetch_server(crate::runtime::http::Request::get("/api/echo"))
        .await
        .unwrap();
    assert_eq!(reply.json().unwrap()["auth"], basic_auth_header(PASSWORD));
    assert!(matches!(
        runtime
            .fetch_server(crate::runtime::http::Request::get("/api/moved"))
            .await,
        Err(crate::runtime::http::HttpError::Redirect)
    ));
    runtime.close().await;
}

#[test]
fn classify_requires_a_2x_version_text() {
    assert_eq!(classify("2.0.28"), Some((true, "2.0.28".into())));
    assert_eq!(classify("1.15.13").map(|found| found.0), Some(false));
    assert_eq!(classify("not a version"), None);
}

#[tokio::test]
async fn dropped_reconnect_future_restores_reconnect_allowed() {
    let fixture = owned().await;
    let mut runtime = fixture.started().await;
    fixture.mock.end(0);
    assert_eq!(runtime.next().await.unwrap_err(), STREAM_ENDED);
    let _stalled = fixture.mock.hold_next();
    {
        let mut reopening = Box::pin(runtime.reconnect_with(Duration::from_secs(10), None));
        tokio::select! {
            _ = &mut reopening => panic!("stalled reconnect must not complete"),
            _ = fixture.mock.requested.notified() => {}
        }
        // Dropping `reopening` here simulates an outer timeout/select cancelling reconnect_with.
    }
    let release = fixture.mock.hold_next();
    let (reopened, ()) = tokio::join!(
        runtime.reconnect_with(Duration::from_secs(5), None),
        async {
            fixture.mock.requested.notified().await;
            let _ = release.send(());
        }
    );
    reopened.expect("subsequent reconnect must succeed after dropped attempt");
    runtime.close().await;
}

#[cfg(unix)]
#[path = "runtime_owned_tests.rs"]
mod owned_process;
