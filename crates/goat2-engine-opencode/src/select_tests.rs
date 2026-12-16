use super::*;
use axum::{
    Router,
    http::{StatusCode, header},
    routing::get,
};

#[test]
fn cli_versions_match_v1_boundaries_and_prereleases() {
    for (text, expected) in [
        (
            "opencode v2.0.3-rc.2 (linux)",
            Some((Generation::V2, "2.0.3-rc.2")),
        ),
        ("opencode 1.19.4", Some((Generation::V1, "1.19.4"))),
        ("build2.0.3artifact", None),
        ("opencode 2.0.0-01", None),
        ("2.0.0.foo", None),
    ] {
        assert_eq!(
            classify_cli(text),
            expected.map(|(generation, version)| Probed {
                generation,
                version: version.into()
            }),
            "{text}"
        );
    }
}

#[test]
fn probes_require_the_expected_json_shape() {
    let reply = Reply {
        status: 200,
        content_type: Some("application/json".into()),
        body: br#"{"version":"2.0.28","pid":1}"#.to_vec(),
    };
    assert_eq!(
        classify_response("/api/info", &reply).unwrap().generation,
        Generation::V2
    );
    assert!(classify_response("/global/health", &reply).is_none());
    let mut wrong = reply.clone();
    wrong.content_type = Some("text/html".into());
    assert!(classify_response("/api/info", &wrong).is_none());
}

async fn serve(router: Router) -> (String, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let task = tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });
    (format!("http://{address}"), task)
}

#[tokio::test]
async fn external_falls_back_to_health_and_handles_unauthorized() {
    let (url, task) = serve(
        Router::new()
            .route(
                "/api/info",
                get(|| async {
                    (
                        StatusCode::OK,
                        [(header::CONTENT_TYPE, "text/html")],
                        "wrong",
                    )
                }),
            )
            .route(
                "/global/health",
                get(|| async {
                    axum::Json(serde_json::json!({"healthy": true, "version": "1.2"}))
                }),
            ),
    )
    .await;
    let server = ExternalServer {
        url,
        password: String::new(),
    };
    assert_eq!(
        external(&server).await.unwrap(),
        Probed {
            generation: Generation::V1,
            version: "1.2".into()
        }
    );
    task.abort();
    let (url, task) = serve(Router::new().route(
        "/api/info",
        get(|| async { (StatusCode::UNAUTHORIZED, "x".repeat(4 * 1024 * 1024 + 1)) }),
    ))
    .await;
    assert_eq!(
        external(&ExternalServer {
            url,
            password: "secret".into()
        })
        .await
        .unwrap_err(),
        "401 Unauthorized: the OpenCode server rejected the password."
    );
    task.abort();
}

#[tokio::test]
async fn external_refuses_redirects_and_oversized_bodies() {
    let (url, task) = serve(Router::new().route(
        "/api/info",
        get(|| async {
            (
                StatusCode::FOUND,
                [(header::LOCATION, "http://127.0.0.1:1/")],
            )
        }),
    ))
    .await;
    assert_eq!(
        external(&ExternalServer {
            url,
            password: "secret".into()
        })
        .await
        .unwrap_err(),
        "Couldn't reach the OpenCode server."
    );
    task.abort();
    let (url, task) = serve(
        Router::new()
            .route(
                "/api/info",
                get(|| async {
                    (
                        [(header::CONTENT_TYPE, "application/json")],
                        "x".repeat(4 * 1024 * 1024 + 1),
                    )
                }),
            )
            .route("/global/health", get(|| async { StatusCode::NOT_FOUND })),
    )
    .await;
    assert_eq!(
        external(&ExternalServer {
            url,
            password: String::new()
        })
        .await
        .unwrap_err(),
        "The server did not identify itself as OpenCode."
    );
    task.abort();
}

#[tokio::test]
async fn external_preserves_insecure_credentials_error_for_remote_http() {
    let err = external(&ExternalServer {
        url: "http://10.0.0.5:4096".into(),
        password: "secret-password".into(),
    })
    .await
    .unwrap_err();
    assert!(
        err.contains("https://"),
        "expected HTTPS guidance, got: {err}"
    );
    assert!(!err.contains("secret-password"));
}

#[cfg(unix)]
#[tokio::test]
async fn local_version_retries_failures_and_reuses_success() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join("opencode");
    std::fs::write(
        &program,
        "#!/bin/sh\necho call >> calls\n[ -e ready ] || exit 1\necho 2.0.3\n",
    )
    .unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    let spec = goat2_engine_api::LaunchSpec {
        binary: Some(program),
        ..Default::default()
    };
    // Count actual process launches on a cacheable native image. The test probe
    // controls the answer without requiring a particular OpenCode installation.
    let mut command =
        goat2_engine_sdk::process::Launch::new(std::env::current_exe().unwrap()).arg("--version");
    command.cwd = Some(dir.path().to_owned());
    let probe = || async {
        cached_local(
            &command,
            local(&mut Some(spec.clone().into()), Some(dir.path())),
        )
        .await
    };
    assert!(probe().await.is_err());
    std::fs::write(dir.path().join("ready"), "").unwrap();
    for _ in 0..2 {
        assert_eq!(probe().await.unwrap().version, "2.0.3");
    }
    assert_eq!(
        std::fs::read_to_string(dir.path().join("calls")).unwrap(),
        "call\ncall\n"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn scripted_selector_rechecks_the_downstream_cli_generation() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("opencode");
    std::fs::write(&path, "#!/bin/sh\ncat current-version\n").unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    let spec = goat2_engine_api::LaunchSpec {
        binary: Some(path),
        ..Default::default()
    };
    for (version, expected) in [("1.2.3", Generation::V1), ("2.0.0", Generation::V2)] {
        std::fs::write(dir.path().join("current-version"), version).unwrap();
        assert_eq!(
            local(&mut Some(spec.clone().into()), Some(dir.path()))
                .await
                .unwrap()
                .generation,
            expected
        );
    }
}
