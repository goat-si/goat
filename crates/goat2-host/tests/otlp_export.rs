//! The opt-in OTLP export (goat2-host-diagnostics `otlp`) in the real `goat2-host` binary: nothing leaves without
//! GOAT2_OTLP_ENDPOINT, both listeners are traced with it, and no child of the host sees the collector's credentials.
#![cfg(unix)]

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;

use std::io::{BufRead as _, BufReader};
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::Request;
use tracing_subscriber::util::SubscriberInitExt as _;

const CREDENTIAL: &str = "Bearer%20hunter2";

/// Path, authorization header and body of each request a collector got.
type Requests = Arc<Mutex<Vec<(String, String, String)>>>;

async fn collector() -> (Requests, String) {
    let requests = Requests::default();
    let kept = requests.clone();
    let take = async move |request: Request| {
        let (parts, body) = request.into_parts();
        let body = axum::body::to_bytes(body, usize::MAX).await.unwrap();
        let authorization = parts.headers.get("authorization");
        kept.lock().unwrap().push((
            parts.uri.path().to_owned(),
            authorization.map_or_else(String::new, |v| v.to_str().unwrap().to_owned()),
            String::from_utf8(body.to_vec()).unwrap(),
        ));
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let app = axum::Router::new().fallback(take);
    tokio::spawn(async move { axum::serve(listener, app).await });
    (requests, address)
}

/// Counts connections and answers none.
async fn silent_listener() -> (Arc<AtomicUsize>, String) {
    let connections = Arc::new(AtomicUsize::new(0));
    let counted = connections.clone();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        while listener.accept().await.is_ok() {
            counted.fetch_add(1, Ordering::Relaxed);
        }
    });
    (connections, address)
}

/// A login shell that writes down which collector variables it inherited, never a value.
fn login_shell(dir: &Path) -> std::path::PathBuf {
    let shell = dir.join("shell");
    let script = format!(
        "#!/bin/sh\necho \"asked ${{GOAT2_OTLP_ENDPOINT+endpoint}}${{GOAT2_OTLP_HEADERS+headers}}\" >> '{}'\nexec /bin/sh \"$@\"\n",
        dir.join("shell.log").display()
    );
    std::fs::write(&shell, script).unwrap();
    std::fs::set_permissions(&shell, std::fs::Permissions::from_mode(0o755)).unwrap();
    shell
}

fn serve(dir: &Path, args: &[&str], env: &[(&str, &str)]) -> Child {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_goat2-host"));
    goat2_engine_api::process::scrub_host_runtime_env(&mut cmd);
    cmd.args(["serve", "--port", "0", "--data-dir"])
        .arg(dir)
        .args(args)
        .env("GOAT2_ENGINE", "fake")
        .env("SHELL", login_shell(dir))
        .env_remove("GOAT2_LOG")
        .env_remove("GOAT2_SHELL_PROBE")
        .envs(env.iter().copied())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(std::fs::File::create(dir.join("stderr.log")).unwrap());
    cmd.spawn().unwrap()
}

/// Waits for the host's ready line, asks /health twice and stops it.
async fn use_and_stop(dir: &Path, mut host: Child) {
    let mut output = BufReader::new(host.stdout.take().unwrap());
    let ready = tokio::task::spawn_blocking(move || {
        let mut line = String::new();
        output.read_line(&mut line).unwrap();
        // The pipe stays open: the host may print again.
        (line, output)
    });
    let (line, _output) = tokio::time::timeout(Duration::from_secs(60), ready)
        .await
        .expect("the host never got ready")
        .unwrap();
    let ready: serde_json::Value = serde_json::from_str(&line).unwrap();
    let port = &ready["port"];
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    for _ in 0..2 {
        let url = format!("http://127.0.0.1:{port}/health");
        assert!(client.get(url).send().await.unwrap().status().is_success());
    }
    let data_dir = dir.to_path_buf();
    let report = tokio::task::spawn_blocking(move || {
        // Reaped here, so the stop sees the process go.
        let waiting = std::thread::spawn(move || host.wait());
        let report = goat2_host::server::request_stop(&data_dir);
        waiting.join().unwrap().unwrap();
        report
    });
    assert_eq!(report.await.unwrap().unwrap()["stopped"], true);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_service_host_exports_what_service_env_asks_for() {
    let dir = tempfile::tempdir().unwrap();
    let (requests, address) = collector().await;
    let (proxied, proxy) = silent_listener().await;
    let service_env = dir.path().join("service.env");
    let lines =
        format!("GOAT2_OTLP_ENDPOINT={address}\nGOAT2_OTLP_HEADERS=authorization={CREDENTIAL}\n");
    std::fs::write(&service_env, lines).unwrap();
    std::fs::set_permissions(&service_env, std::fs::Permissions::from_mode(0o600)).unwrap();
    let host = serve(
        dir.path(),
        &["--service-unit", "otlp-test"],
        &[("HTTP_PROXY", &proxy), ("http_proxy", &proxy)],
    );
    use_and_stop(dir.path(), host).await;

    let requests = requests.lock().unwrap();
    let bodies = |path: &str| -> String {
        let of_path = requests.iter().filter(|(p, ..)| p == path);
        of_path.map(|(.., body)| body.as_str()).collect()
    };
    let traces = bodies("/v1/traces");
    assert!(traces.contains(r#""stringValue":"/health""#), "{traces}");
    assert!(traces.contains(r#""stringValue":"goat2-host""#), "{traces}");
    assert!(bodies("/v1/metrics").contains("goat2.host.uptime"));
    assert!(requests.iter().all(|(_, auth, _)| auth == "Bearer hunter2"));
    let folder = dir.path().file_name().unwrap().to_str().unwrap();
    assert!(!traces.contains(folder), "no path leaves: {traces}");
    assert_eq!(
        proxied.load(Ordering::Relaxed),
        0,
        "a loopback collector needs no proxy"
    );

    let shell = std::fs::read_to_string(dir.path().join("shell.log")).unwrap();
    assert!(shell.lines().all(|line| line == "asked "), "{shell}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn without_the_endpoint_nothing_is_sent() {
    let dir = tempfile::tempdir().unwrap();
    let (connections, address) = silent_listener().await;
    let host = serve(
        dir.path(),
        &[],
        &[
            ("OTEL_EXPORTER_OTLP_ENDPOINT", &address),
            ("GOAT2_OTLP_HEADERS", "authorization=x"),
        ],
    );
    use_and_stop(dir.path(), host).await;
    assert_eq!(connections.load(Ordering::Relaxed), 0);
    let stderr = std::fs::read_to_string(dir.path().join("stderr.log")).unwrap();
    assert!(!stderr.contains("telemetry"), "{stderr}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_bad_endpoint_turns_the_export_off_and_is_not_repeated() {
    let dir = tempfile::tempdir().unwrap();
    let endpoint = "https://someone:hunter2@otel.example.com";
    let host = serve(dir.path(), &[], &[("GOAT2_OTLP_ENDPOINT", endpoint)]);
    use_and_stop(dir.path(), host).await;
    let stderr = std::fs::read_to_string(dir.path().join("stderr.log")).unwrap();
    assert!(
        stderr.contains("telemetry export is off: GOAT2_OTLP_ENDPOINT"),
        "{stderr}"
    );
    assert!(!stderr.contains("hunter2"), "{stderr}");
}

/// Agents reach GOAT on a listener of their own, whose requests the main router never sees. Also: the export takes its
/// spans while GOAT2_LOG's default (warn) keeps them out of the log, which stays as it is without the export.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_agents_listener_is_traced_once_and_the_log_stays_quiet() {
    use goat2_host::diagnostics::otlp;

    let (requests, address) = collector().await;
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("log");
    let writer = Mutex::new(std::fs::File::create(&log).unwrap());
    let config = otlp::Config::parse(Some(&address), None).unwrap().unwrap();
    let (layer, worker) = otlp::exporter(config);
    goat2_host::logging::subscriber_with_export("warn".into(), writer, false, None, layer).init();
    let level = tracing::level_filters::LevelFilter::current();
    assert_eq!(
        level,
        tracing::Level::INFO,
        "nothing prepares debug or trace lines"
    );
    let export = worker.spawn().unwrap();

    let config = goat2_host::config::HostConfig {
        data_dir: dir.path().join("data"),
        port: 0,
        ui_token: Some("ui-secret".into()),
        engine: goat2_host::config::EngineChoice::Fake,
        codex_bin: None,
        claude_bin: None,
        grok_bin: None,
        fx_bin: None,
        antigravity_bin: None,
        exit_on_stdin_close: false,
        owner: Default::default(),
        owner_id: None,
    };
    let running = goat2_host::server::start(config).await.unwrap();
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let answer = client.post(running.agent_mcp_url()).body("{}").send().await;
    let status = answer.unwrap().status().as_u16().to_string();
    tracing::info!(target: "goat2_host::test", "an info line");
    tracing::warn!(target: "goat2_host::test", "a warning");
    tracing::warn!(target: "tungstenite::protocol", "a transport warning");
    running.shutdown().await;
    export.shutdown().await;

    let requests = requests.lock().unwrap();
    let traces: String = requests
        .iter()
        .filter(|(path, ..)| path == "/v1/traces")
        .map(|(.., body)| body.as_str())
        .collect();
    assert_eq!(
        traces.matches(r#""stringValue":"/mcp""#).count(),
        1,
        "{traces}"
    );
    assert!(
        traces.contains(&format!(r#""intValue":"{status}""#)),
        "{traces}"
    );
    let log = std::fs::read_to_string(log).unwrap();
    assert!(
        log.contains("a warning") && log.contains("a transport warning"),
        "{log}"
    );
    assert!(
        !log.contains("an info line") && !log.contains("http.server.request"),
        "{log}"
    );
}
