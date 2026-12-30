//! Local device host lifecycle (`expo-device-hub`).
//!
//! Port of GOAT 1 `LocalDeviceHost.ts` (`916b5ccc1b2`). Spawns `expo-device-hub` strictly on
//! loopback `127.0.0.1`, tracks `<dataDir>/device/hub.json` to reap orphaned hubs safely, and
//! shuts the hub down cleanly.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use tokio::process::{Child, Command};
use tokio::sync::Mutex;

pub use super::local_host_proc::{
    HubStateRecord, is_pid_alive, read_hub_state_record, reap_stale_hub,
    terminate_child_gracefully, wait_for_http_ready, write_hub_state_record,
};
use super::local_host_proc::{is_child_alive, reserve_loopback_port, spawn_output_drain};
use super::toolchain::{
    DeviceHelperPaths, DeviceToolKind, DeviceToolPaths, device_hub_version, device_state_dir,
    diagnose_local_host, ensure_device_hub, inspect_tool_versions, is_device_hub_installed,
    platform_availability, prune_old_tool_versions, resolve_helper_paths, resolve_node_executable,
};
use super::warn_limit::{WarnLimiter, exit_code};
use super::{
    DeviceError, DeviceHostDiagnostics, DeviceHostKind, DeviceHostStatus, DeviceHostSummary,
    DevicePlatform, LOCAL_DEVICE_HOST_ID, LOCAL_DEVICE_HOST_LABEL, device_tool_install_message,
};

const HUB_READY_TIMEOUT: Duration = Duration::from_secs(30);
const HUB_SHUTDOWN_GRACE: Duration = Duration::from_secs(3);

/// Snapshot of a ready local device host.
#[derive(Debug, Clone)]
pub struct LocalHostReady {
    pub origin: String,
    pub node_path: Option<PathBuf>,
    pub helpers: DeviceHelperPaths,
}

struct RunningHub {
    child: Child,
    /// The hub's process tree (Windows job): what the hub starts ends with it, and when the
    /// host dies, instead of surviving an update (#4771). Unix keeps its own handling.
    tree: goat2_engine_api::spawn_guard::ProcessTree,
    pid: u32,
    origin: String,
    node_path: PathBuf,
    version: String,
    helpers: DeviceHelperPaths,
    /// The `EXPO_DEVICE_HUB_EMULATOR_EXTRA_ARGS` the hub got: an emulator GOAT starts itself gets the same (#6553).
    emulator_extra_args: Option<String>,
}

#[derive(Default)]
struct LocalHostRuntime {
    hub: Option<RunningHub>,
}

/// Manages local `expo-device-hub` child processes.
pub struct LocalDeviceHost {
    data_dir: PathBuf,
    start_lock: Arc<Mutex<()>>,
    /// One Android emulator GOAT starts itself at a time, so two never take the same console port (#6553).
    direct_boot_lock: Arc<Mutex<()>>,
    runtime: Arc<Mutex<LocalHostRuntime>>,
    http: reqwest::Client,
    warnings: WarnLimiter,
}

impl LocalDeviceHost {
    pub fn new(data_dir: PathBuf) -> Self {
        let http = super::proxy::build_hub_http_client();
        Self {
            data_dir,
            start_lock: Arc::new(Mutex::new(())),
            direct_boot_lock: Arc::new(Mutex::new(())),
            runtime: Arc::new(Mutex::new(LocalHostRuntime::default())),
            http,
            warnings: WarnLimiter::default(),
        }
    }

    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    pub(crate) fn direct_boot_lock(&self) -> &Mutex<()> {
        &self.direct_boot_lock
    }

    pub fn http(&self) -> &reqwest::Client {
        &self.http
    }

    pub fn diagnostics(&self) -> DeviceHostDiagnostics {
        diagnose_local_host()
    }

    pub fn hub_state_path(&self) -> PathBuf {
        device_state_dir(&self.data_dir).join("hub.json")
    }

    /// Legacy hub state path from before external `agent-device` CLI retirement.
    fn legacy_hub_state_path(&self) -> PathBuf {
        device_state_dir(&self.data_dir)
            .join("agent-device")
            .join("hub.json")
    }

    async fn reap_legacy_hub_state(&self) {
        let legacy_path = self.legacy_hub_state_path();
        if let Some(parent) = legacy_path.parent()
            && std::fs::symlink_metadata(parent)
                .is_ok_and(|meta| !meta.file_type().is_symlink() && meta.file_type().is_dir())
        {
            reap_stale_hub(&legacy_path).await;
            let _ = tokio::fs::remove_dir(parent).await;
        }
    }

    pub async fn summary(&self) -> DeviceHostSummary {
        let platforms = vec![
            platform_availability(DevicePlatform::Ios),
            platform_availability(DevicePlatform::Android),
        ];
        let hub_installed = is_device_hub_installed(&self.data_dir);

        let running_hub = {
            let mut rt = self.runtime.lock().await;
            rt.hub
                .as_mut()
                .and_then(|hub| is_child_alive(&mut hub.child).then(|| hub.version.clone()))
        };

        let tools = inspect_tool_versions(&self.data_dir, running_hub.as_deref());

        DeviceHostSummary {
            id: LOCAL_DEVICE_HOST_ID.to_owned(),
            kind: DeviceHostKind::Local,
            label: LOCAL_DEVICE_HOST_LABEL.to_owned(),
            platforms,
            tools: Some(tools),
            tool_inspection_error: None,
            hub_installed,
            agent_device_installed: false,
        }
    }

    pub async fn hub_origin(&self) -> Option<String> {
        let mut rt = self.runtime.lock().await;
        self.forget_exited_hub(&mut rt);
        rt.hub.as_ref().map(|hub| hub.origin.clone())
    }

    /// Drops a hub that ended on its own, noting its exit code (never its output) in the host log.
    fn forget_exited_hub(&self, rt: &mut LocalHostRuntime) {
        let Some(hub) = rt.hub.as_mut() else { return };
        let exited = match hub.child.try_wait() {
            Ok(None) => return,
            Ok(Some(status)) => exit_code(status),
            Err(_) => None,
        };
        rt.hub = None;
        if self.warnings.admit("exited", "hub") {
            tracing::warn!(exit_code = exited, "device hub exited");
        }
    }

    pub async fn current_ready(&self) -> Option<LocalHostReady> {
        let mut rt = self.runtime.lock().await;
        self.forget_exited_hub(&mut rt);
        rt.hub.as_ref().map(|hub| LocalHostReady {
            origin: hub.origin.clone(),
            node_path: Some(hub.node_path.clone()),
            helpers: hub.helpers.clone(),
        })
    }

    /// The emulator arguments the running hub got, `None` while no hub runs.
    pub(crate) async fn emulator_extra_args(&self) -> Option<String> {
        let mut rt = self.runtime.lock().await;
        let hub = rt.hub.as_mut()?;
        if is_child_alive(&mut hub.child) {
            hub.emulator_extra_args.clone()
        } else {
            None
        }
    }

    pub async fn ensure_ready<F>(&self, on_phase: F) -> Result<LocalHostReady, DeviceError>
    where
        F: Fn(DeviceHostStatus, Option<String>) + Send + Sync,
    {
        let _lock = self.start_lock.lock().await;
        self.ensure_ready_locked(&on_phase).await
    }

    async fn ensure_ready_locked<F>(&self, on_phase: &F) -> Result<LocalHostReady, DeviceError>
    where
        F: Fn(DeviceHostStatus, Option<String>) + Send + Sync,
    {
        if let Some(ready) = self.current_ready().await {
            return Ok(ready);
        }
        let node_path = resolve_node_executable().ok_or_else(|| {
            DeviceError::host_unavailable(
                LOCAL_DEVICE_HOST_ID,
                "Node.js was not found on PATH. Local device support requires Node.js.",
            )
        })?;
        if !is_device_hub_installed(&self.data_dir) {
            let inventory = self.summary().await;
            let detail =
                device_tool_install_message("device hub", inventory.tools.as_ref().map(|t| &t.hub));
            on_phase(DeviceHostStatus::Installing, Some(detail));
        }
        let hub_tool = ensure_device_hub(&self.data_dir).await?;
        on_phase(DeviceHostStatus::Starting, None);

        let running_hub = self.spawn_hub(&hub_tool, &node_path).await?;
        prune_old_tool_versions(&self.data_dir, DeviceToolKind::Hub);

        let ready = LocalHostReady {
            origin: running_hub.origin.clone(),
            node_path: Some(running_hub.node_path.clone()),
            helpers: running_hub.helpers.clone(),
        };
        self.runtime.lock().await.hub = Some(running_hub);
        Ok(ready)
    }

    pub async fn stop_hub(&self) {
        let _lock = self.start_lock.lock().await;
        let hub = self.runtime.lock().await.hub.take();
        if let Some(mut running) = hub {
            terminate_child_gracefully(&mut running.child, running.pid, HUB_SHUTDOWN_GRACE).await;
            running.tree.close();
            let _ = tokio::fs::remove_file(self.hub_state_path()).await;
            tracing::info!(pid = running.pid, "Stopped idle device hub");
        }
    }

    pub async fn shutdown(&self) {
        let _lock = self.start_lock.lock().await;
        let hub = self.runtime.lock().await.hub.take();
        if let Some(mut running) = hub {
            terminate_child_gracefully(&mut running.child, running.pid, HUB_SHUTDOWN_GRACE).await;
            running.tree.close();
            let _ = tokio::fs::remove_file(self.hub_state_path()).await;
        }
    }

    async fn spawn_hub(
        &self,
        hub_tool: &DeviceToolPaths,
        node_path: &Path,
    ) -> Result<RunningHub, DeviceError> {
        reap_stale_hub(&self.hub_state_path()).await;
        self.reap_legacy_hub_state().await;
        let state_dir = device_state_dir(&self.data_dir);
        let _ = tokio::fs::create_dir_all(&state_dir).await;

        let port = reserve_loopback_port()?;
        let origin = format!("http://127.0.0.1:{port}");
        let entry_str = hub_tool.entry_path.to_string_lossy().into_owned();
        let mut args = vec![
            entry_str.clone(),
            "--port".to_owned(),
            port.to_string(),
            "--host".to_owned(),
            "127.0.0.1".to_owned(),
            "--hide-sidebar".to_owned(),
            "--hide-boot-device".to_owned(),
        ];
        if !cfg!(target_os = "macos") {
            args.push("--platform".to_owned());
            args.push("android".to_owned());
        }

        let node_program = goat2_host_kit::fenced_start::unchangeable(node_path)
            .await
            .map_err(|err| {
                DeviceError::operation_failed("start_hub", "command_failed", err.to_string(), false)
            })?;
        let mut cmd = Command::new(node_program);
        use goat2_engine_api::spawn_guard::NoConsoleWindow;
        cmd.no_console_window();
        goat2_engine_api::process::scrub_host_runtime_env(cmd.as_std_mut());
        cmd.args(&args)
            .envs(super::android_env::device_host_env_overrides_os());
        let mut emulator_extra_args = None;
        if let Some(sdk) = super::android_env::find_android_sdk()
            && let Some(emulator) = sdk.emulator
        {
            let mut cameras = Vec::new();
            let contains_word = |haystack: &str, word: &str| {
                haystack.match_indices(word).any(|(start, _)| {
                    let prev_ok = haystack[..start]
                        .chars()
                        .next_back()
                        .is_none_or(|c| !c.is_alphanumeric() && c != '_');
                    let next_ok = haystack[start + word.len()..]
                        .chars()
                        .next()
                        .is_none_or(|c| !c.is_alphanumeric() && c != '_');
                    prev_ok && next_ok
                })
            };
            for (facing, value) in [
                ("front", "-camera-front emulated"),
                ("back", "-camera-back emulated"),
            ] {
                if let Some(output) =
                    emulator_probe(&emulator, &format!("-help-camera-{facing}")).await
                {
                    let help = format!(
                        "{} {}",
                        String::from_utf8_lossy(&output.stdout),
                        String::from_utf8_lossy(&output.stderr)
                    );
                    if output.status.success()
                        && contains_word(&help, "emulated")
                        && !contains_word(&help, "imagefile")
                    {
                        cameras.push(value);
                    }
                }
            }
            let headless = cfg!(target_os = "linux")
                && std::env::var_os("DISPLAY").is_none()
                && std::env::var_os("WAYLAND_DISPLAY").is_none()
                && !Path::new("/dev/dri").exists();
            let version = if headless {
                emulator_probe(&emulator, "-version").await.and_then(|o| {
                    super::android_env::parse_emulator_version(&format!(
                        "{} {}",
                        String::from_utf8_lossy(&o.stdout),
                        String::from_utf8_lossy(&o.stderr)
                    ))
                })
            } else {
                None
            };
            let existing = std::env::var("EXPO_DEVICE_HUB_EMULATOR_EXTRA_ARGS").ok();
            let extra_args = super::android_env::build_emulator_extra_args(
                existing.as_deref(),
                cfg!(any(target_os = "macos", windows)),
                headless,
                version,
                &cameras,
                std::thread::available_parallelism().ok().map(usize::from),
            );
            cmd.env("EXPO_DEVICE_HUB_EMULATOR_EXTRA_ARGS", &extra_args);
            emulator_extra_args = Some(extra_args);
        }
        #[cfg(target_os = "linux")]
        if std::env::var_os("XDG_RUNTIME_DIR").is_none() {
            use std::os::unix::fs::MetadataExt;
            let uid = unsafe { libc::geteuid() };
            let dir = format!("/run/user/{uid}");
            if std::fs::metadata(&dir).is_ok_and(|m| m.is_dir() && m.uid() == uid) {
                cmd.env("XDG_RUNTIME_DIR", dir);
            }
        }
        cmd.stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .stdin(Stdio::null())
            .kill_on_drop(true);

        let (mut child, tree) =
            goat2_engine_api::spawn_guard::ProcessTree::spawn(&mut cmd, |cmd| {
                goat2_engine_api::spawn_guard::spawn_locked(|| cmd.spawn())
            })
            .map_err(|err| {
                DeviceError::host_unavailable(
                    LOCAL_DEVICE_HOST_ID,
                    format!("Failed starting the device hub: {err}"),
                )
            })?;
        let pid = child.id().unwrap_or(0);
        if let Some(stdout) = child.stdout.take() {
            spawn_output_drain(stdout, pid, "stdout");
        }
        if let Some(stderr) = child.stderr.take() {
            spawn_output_drain(stderr, pid, "stderr");
        }

        if let Err(err) = wait_for_http_ready(
            &self.http,
            &origin,
            "/readyz",
            HUB_READY_TIMEOUT,
            Some(&mut child),
        )
        .await
        {
            terminate_child_gracefully(&mut child, pid, HUB_SHUTDOWN_GRACE).await;
            tree.close();
            return Err(err);
        }

        let record = HubStateRecord {
            pid,
            port,
            entry_path: entry_str,
            version: Some(device_hub_version().to_owned()),
            node_path: Some(node_path.to_string_lossy().into_owned()),
            written_at_ms: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .ok()
                .and_then(|d| u64::try_from(d.as_millis()).ok()),
        };
        let _ = write_hub_state_record(&self.hub_state_path(), &record).await;
        tracing::info!(pid, port, "Device hub started");

        Ok(RunningHub {
            child,
            tree,
            pid,
            origin,
            node_path: node_path.to_path_buf(),
            version: device_hub_version().to_owned(),
            helpers: resolve_helper_paths(hub_tool),
            emulator_extra_args,
        })
    }
}

async fn emulator_probe(emulator: &Path, arg: &str) -> Option<std::process::Output> {
    let emulator = goat2_host_kit::fenced_start::unchangeable(emulator)
        .await
        .ok()?;
    let mut cmd = Command::new(emulator);
    use goat2_engine_api::spawn_guard::NoConsoleWindow;
    cmd.no_console_window();
    goat2_engine_api::process::scrub_host_runtime_env(cmd.as_std_mut());
    cmd.arg(arg)
        .envs(super::android_env::device_host_env_overrides_os())
        .kill_on_drop(true);
    tokio::time::timeout(
        std::time::Duration::from_secs(5),
        goat2_engine_api::spawn_guard::tokio_output(&mut cmd),
    )
    .await
    .ok()?
    .ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::Router;
    use axum::http::StatusCode;
    use axum::routing::get;
    use std::sync::atomic::{AtomicUsize, Ordering};
    #[cfg(unix)]
    use std::time::Instant;

    /// Windows recognises a stale hub by its executable and by having been created no later than
    /// the record; a reused pid (created after it) or a record from an older host matches nothing.
    #[test]
    fn stale_hub_identity_needs_same_image_and_an_earlier_start() {
        let node = if cfg!(windows) {
            r"C:\Program Files\GOAT 2\GOAT 2.exe"
        } else {
            "/opt/goat2/goat2"
        };
        let record = HubStateRecord {
            pid: 4242,
            port: 41234,
            entry_path: "cli.mjs".to_owned(),
            version: None,
            node_path: Some(node.to_owned()),
            written_at_ms: Some(1_000),
        };
        let matches = super::super::local_host_proc::stale_hub_identity_matches;
        assert!(matches(&record, Path::new(node), 999));
        assert!(matches(&record, Path::new(node), 1_000));
        assert!(
            !matches(&record, Path::new(node), 1_001),
            "a reused pid starts later"
        );
        assert!(!matches(&record, Path::new("/usr/bin/other"), 999));
        let legacy: HubStateRecord =
            serde_json::from_str(r#"{"pid":4242,"port":41234,"entryPath":"cli.mjs"}"#).unwrap();
        assert!(!matches(&legacy, Path::new(node), 0));
    }

    #[tokio::test]
    async fn hub_state_record_roundtrip_and_stale_reap_removes_dead_pid() {
        let tmp = tempfile::tempdir().unwrap();
        let host = LocalDeviceHost::new(tmp.path().to_path_buf());
        let state_path = host.hub_state_path();
        assert_eq!(state_path, tmp.path().join("device").join("hub.json"));
        let rec = HubStateRecord {
            pid: 999_999_999,
            port: 41234,
            entry_path: "/nonexistent/expo-device-hub/cli.mjs".to_owned(),
            version: Some("0.19.1".to_owned()),
            node_path: None,
            written_at_ms: None,
        };
        write_hub_state_record(&state_path, &rec).await.unwrap();
        assert_eq!(read_hub_state_record(&state_path).await.unwrap(), rec);
        reap_stale_hub(&state_path).await;
        assert!(!state_path.exists());

        // Legacy hub.json from retired CLI builds is reaped and its empty folder removed.
        let legacy_path = host.legacy_hub_state_path();
        write_hub_state_record(&legacy_path, &rec).await.unwrap();
        host.reap_legacy_hub_state().await;
        assert!(!legacy_path.exists());
        assert!(!legacy_path.parent().unwrap().exists());
    }

    #[tokio::test]
    async fn wait_for_http_ready_succeeds_after_transient_503() {
        let attempts = Arc::new(AtomicUsize::new(0));
        let attempts_clone = attempts.clone();
        let app = Router::new().route(
            "/readyz",
            get(move || {
                let hits = attempts_clone.clone();
                async move {
                    if hits.fetch_add(1, Ordering::SeqCst) == 0 {
                        StatusCode::SERVICE_UNAVAILABLE
                    } else {
                        StatusCode::OK
                    }
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let http = reqwest::Client::new();
        wait_for_http_ready(
            &http,
            &format!("http://{addr}"),
            "/readyz",
            Duration::from_secs(5),
            None,
        )
        .await
        .unwrap();
        assert!(attempts.load(Ordering::SeqCst) >= 2);
        server.abort();
    }

    /// B10: a hub that dies on its own leaves its exit code in the host log, once.
    #[cfg(unix)]
    #[tokio::test]
    async fn b10_a_hub_that_exits_on_its_own_is_logged_with_its_exit_code() {
        let log = crate::device::log_capture::LogCapture::start();
        let tmp = tempfile::tempdir().unwrap();
        let host = LocalDeviceHost::new(tmp.path().to_path_buf());
        for round in 0..2 {
            let ready = tmp.path().join(format!("ready-{round}"));
            let go = tmp.path().join(format!("go-{round}"));
            let mut cmd = Command::new("/bin/sh");
            cmd.arg("-c")
                .arg(r#"printf ready > "$1"; while [ ! -f "$2" ]; do sleep 0.05; done; exit 7"#)
                .arg("hub")
                .args([&ready, &go])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            let (child, tree) =
                goat2_engine_api::spawn_guard::ProcessTree::spawn(&mut cmd, |cmd| {
                    goat2_engine_api::spawn_guard::spawn_locked(|| cmd.spawn())
                })
                .unwrap();
            let pid = child.id().unwrap();
            host.runtime.lock().await.hub = Some(RunningHub {
                child,
                tree,
                pid,
                origin: "http://127.0.0.1:9".to_owned(),
                node_path: PathBuf::from("/bin/sh"),
                version: "0".to_owned(),
                helpers: DeviceHelperPaths::default(),
                emulator_extra_args: None,
            });
            let start_deadline = Instant::now() + Duration::from_secs(10);
            while !ready.is_file() {
                assert!(Instant::now() < start_deadline, "fake hub never started");
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            assert!(host.hub_origin().await.is_some());
            assert!(log.warnings().is_empty() || round > 0);

            std::fs::write(&go, b"").unwrap();
            let exit_deadline = Instant::now() + Duration::from_secs(10);
            while host.hub_origin().await.is_some() {
                assert!(Instant::now() < exit_deadline, "fake hub never exited");
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        }
        let lines = log.warnings_with("device hub exited");
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(lines[0].contains("exit_code=7"), "{}", lines[0]);
        for secret in ["SECRET", "127.0.0.1", "/bin/sh"] {
            assert!(!lines[0].contains(secret), "{}", lines[0]);
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn terminate_child_gracefully_waits_for_ready_signal_before_shutdown_deadline() {
        let tmp = tempfile::tempdir().unwrap();
        let ready_file = tmp.path().join("child.ready");
        let script = tmp.path().join("fake-hub.sh");
        std::fs::write(
            &script,
            format!(
                "#!/bin/sh\ntrap 'exit 0' TERM\nprintf ready > '{}'\nwhile true; do sleep 1; done\n",
                ready_file.display()
            ),
        )
        .unwrap();
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        }

        let mut child = crate::device::test_exec::spawn_when_runnable(
            Command::new(&script)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .kill_on_drop(true),
        )
        .await;
        let pid = child.id().unwrap();

        let start_deadline = Instant::now() + Duration::from_secs(10);
        while !ready_file.is_file() {
            assert!(
                Instant::now() < start_deadline,
                "fake child failed to signal readiness within 10s"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }

        terminate_child_gracefully(&mut child, pid, Duration::from_secs(3)).await;
        assert!(!is_child_alive(&mut child));
    }
}
