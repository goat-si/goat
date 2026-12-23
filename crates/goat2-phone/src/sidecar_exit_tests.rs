//! A sidecar that dies after it was ready is noted in the host log with its exit code and nothing else.

use std::fmt::Write as _;
use std::os::unix::fs::PermissionsExt;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use serde_json::json;
use tracing::field::{Field, Visit};

use super::{SidecarConfig, SidecarTransport};
use crate::pin::SIDECAR_VERSION;
use crate::provision::TargetPlatform;

/// Records this thread's events; without a buffer it is never enabled.
struct Sink(Option<Arc<Mutex<Vec<String>>>>);

impl tracing::Subscriber for Sink {
    fn register_callsite(
        &self,
        _: &'static tracing::Metadata<'static>,
    ) -> tracing::subscriber::Interest {
        tracing::subscriber::Interest::sometimes()
    }
    fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
        self.0.is_some()
    }
    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }
    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
    fn event(&self, event: &tracing::Event<'_>) {
        let Some(lines) = &self.0 else { return };
        let mut line = Line(event.metadata().level().to_string());
        event.record(&mut line);
        lines
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(line.0);
    }
    fn enter(&self, _: &tracing::span::Id) {}
    fn exit(&self, _: &tracing::span::Id) {}
}

struct Line(String);

impl Visit for Line {
    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        let _ = write!(self.0, " {}={value:?}", field.name());
    }
}

/// Answers every request, then exits with code 9 when asked to `die`. It prints its ready line only once its socket
/// listens, and the transport waits for that line.
const SCRIPT: &str = r#"#!/usr/bin/env python3
import json, os, socket, sys
if sys.argv[1:] == ["--version"]:
    print("agent-iphone VERSION", flush=True)
    sys.exit(0)
path = sys.argv[sys.argv.index("--socket") + 1]
if os.path.exists(path):
    os.unlink(path)
srv = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
srv.bind(path)
srv.listen(8)
print(json.dumps({"ready": True}), flush=True)
while True:
    conn, _ = srv.accept()
    with conn:
        req = json.loads(conn.makefile("r").readline())
        conn.sendall((json.dumps({"id": req["id"], "ok": True, "result": {}}) + "\n").encode())
    if req["method"] == "die":
        print("SECRET-STDERR", file=sys.stderr, flush=True)
        os._exit(9)
"#;

#[tokio::test]
async fn b10_a_sidecar_that_exits_after_startup_is_logged_once_with_its_exit_code() {
    // Two dispatchers that stay registered keep other test threads from caching this call site as disabled.
    static KEEP: OnceLock<[tracing::Dispatch; 2]> = OnceLock::new();
    KEEP.get_or_init(|| [(); 2].map(|()| tracing::Dispatch::new(Sink(None))));
    let lines = Arc::new(Mutex::new(Vec::new()));
    let _capture = tracing::subscriber::set_default(Sink(Some(lines.clone())));

    let Some(platform) = TargetPlatform::current() else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let host_exe = dir.path().join("goat2-host");
    std::fs::write(&host_exe, b"stub-host").unwrap();
    let base_version = SIDECAR_VERSION.split('-').next().unwrap();
    let sidecar = dir.path().join(platform.binary_file_name());
    std::fs::write(&sidecar, SCRIPT.replace("VERSION", base_version)).unwrap();
    std::fs::set_permissions(&sidecar, std::fs::Permissions::from_mode(0o755)).unwrap();
    let transport = SidecarTransport::new(SidecarConfig {
        socket_path: Some(dir.path().join("exit.sock")),
        data_dir: Some(dir.path().to_path_buf()),
        host_exe: Some(host_exe),
        auto_install: false,
        request_timeout: Duration::from_secs(10),
        ..SidecarConfig::default()
    });
    for _ in 0..2 {
        // The call that notices the exit starts a new sidecar and is answered by it.
        assert!(transport.call_raw("die", json!({})).await.unwrap().ok);
        let deadline = Instant::now() + Duration::from_secs(10);
        while transport.has_running_child().await {
            // discipline-allow: test-wall-clock bounded wait for the fake sidecar to exit
            assert!(Instant::now() < deadline, "the fake sidecar never exited");
            // discipline-allow: test-fixed-sleep poll interval while waiting for that exit
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
    assert!(transport.call_raw("status", json!({})).await.unwrap().ok);
    transport.shutdown().await;

    let exits: Vec<String> = lines
        .lock()
        .unwrap()
        .iter()
        .filter(|line| line.contains("agent-iphone exited after startup"))
        .cloned()
        .collect();
    assert_eq!(exits.len(), 1, "two exits in a row log once: {exits:?}");
    assert!(exits[0].starts_with("WARN"), "{}", exits[0]);
    assert!(exits[0].contains("exit_code=9"), "{}", exits[0]);
    for secret in ["SECRET", "exit.sock"] {
        assert!(!exits[0].contains(secret), "{}", exits[0]);
    }
}
