//! Local device host lifecycle (`expo-device-hub` + lazy `agent-device` HTTP daemon).
//!
//! Port of GOAT 1 `LocalDeviceHost.ts` (`916b5ccc1b2`). Spawns `expo-device-hub` strictly on
//! loopback `127.0.0.1`, tracks `<dataDir>/device/agent-device/hub.json` to reap orphaned hubs
//! safely, manages the lazy `agent-device` HTTP daemon, and shuts both down cleanly.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::process::{Child, Command};
use tokio::sync::Mutex;

pub use super::local_host_proc::{
    AgentDeviceDaemonFile, HubStateRecord, is_pid_alive, read_daemon_file, read_hub_state_record,
    reap_stale_hub, terminate_child_gracefully, wait_for_http_ready, write_hub_state_record,
};
use super::local_host_proc::{is_child_alive, reserve_loopback_port, spawn_output_drain};
use super::toolchain::{
    DeviceHelperPaths, DeviceToolKind, DeviceToolPaths, agent_device_state_dir,
    agent_device_version, device_host_env_overrides, device_hub_version, diagnose_local_host,
    ensure_agent_device, ensure_device_hub, inspect_tool_versions, installed_agent_device_entry,
    is_agent_device_installed, is_device_hub_installed, platform_availability,
    prune_old_tool_versions, resolve_helper_paths, resolve_node_executable,
};
use super::{
    DeviceError, DeviceHostDiagnostics, DeviceHostKind, DeviceHostStatus, DeviceHostSummary,
    DevicePlatform, LOCAL_DEVICE_HOST_ID, LOCAL_DEVICE_HOST_LABEL, device_tool_install_message,
};

const HUB_READY_TIMEOUT: Duration = Duration::from_secs(30);
const DAEMON_READY_TIMEOUT: Duration = Duration::from_secs(30);
const DAEMON_POLL_INTERVAL: Duration = Duration::from_millis(100);
const DAEMON_HEALTH_TIMEOUT: Duration = Duration::from_secs(2);
const DAEMON_STOP_TIMEOUT: Duration = Duration::from_secs(10);
const HUB_SHUTDOWN_GRACE: Duration = Duration::from_secs(3);

/// Active `agent-device` HTTP daemon endpoint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentDaemonEndpoint {
    pub base_url: String,
    pub token: String,
    pub entry_path: PathBuf,
    pub node_path: PathBuf,
    pub version: Option<String>,
    pub pid: Option<u32>,
}

/// Snapshot of a ready local device host.
#[derive(Debug, Clone)]
pub struct LocalHostReady {
    pub origin: String,
    pub node_path: Option<PathBuf>,
    pub helpers: DeviceHelperPaths,
}

/// Snapshot of a ready local device host including its `agent-device` daemon.
#[derive(Debug, Clone)]
pub struct LocalHostAgentReady {
    pub host: LocalHostReady,
    pub agent: AgentDaemonEndpoint,
}

struct RunningHub {
    child: Child,
    pid: u32,
    origin: String,
    node_path: PathBuf,
    version: String,
    helpers: DeviceHelperPaths,
}

#[derive(Default)]
struct LocalHostRuntime {
    hub: Option<RunningHub>,
    agent: Option<AgentDaemonEndpoint>,
}

/// Manages local `expo-device-hub` and `agent-device` child processes.
pub struct LocalDeviceHost {
    data_dir: PathBuf,
    start_lock: Arc<Mutex<()>>,
    runtime: Arc<Mutex<LocalHostRuntime>>,
    http: reqwest::Client,
}

impl LocalDeviceHost {
    pub fn new(data_dir: PathBuf) -> Self {
        let http = super::proxy::build_hub_http_client();
        Self {
            data_dir,
            start_lock: Arc::new(Mutex::new(())),
            runtime: Arc::new(Mutex::new(LocalHostRuntime::default())),
            http,
        }
    }

    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    pub fn http(&self) -> &reqwest::Client {
        &self.http
    }

    pub fn diagnostics(&self) -> DeviceHostDiagnostics {
        diagnose_local_host()
    }

    pub fn hub_state_path(&self) -> PathBuf {
        agent_device_state_dir(&self.data_dir).join("hub.json")
    }

    pub fn daemon_file_path(&self) -> PathBuf {
        agent_device_state_dir(&self.data_dir).join("daemon.json")
    }

    pub async fn summary(&self) -> DeviceHostSummary {
        let platforms = vec![
            platform_availability(DevicePlatform::Ios),
            platform_availability(DevicePlatform::Android),
        ];
        let hub_installed = is_device_hub_installed(&self.data_dir);
        let agent_device_installed = is_agent_device_installed(&self.data_dir);

        let (running_hub, running_agent) = {
            let mut rt = self.runtime.lock().await;
            let hub_ver = rt
                .hub
                .as_mut()
                .and_then(|hub| is_child_alive(&mut hub.child).then(|| hub.version.clone()));
            let agent_ver = rt.agent.as_ref().and_then(|agent| {
                agent.pid.map(is_pid_alive).unwrap_or(true).then(|| {
                    agent
                        .version
                        .clone()
                        .unwrap_or_else(|| agent_device_version().to_owned())
                })
            });
            (hub_ver, agent_ver)
        };

        let tools = inspect_tool_versions(
            &self.data_dir,
            running_hub.as_deref(),
            running_agent.as_deref(),
        );

        DeviceHostSummary {
            id: LOCAL_DEVICE_HOST_ID.to_owned(),
            kind: DeviceHostKind::Local,
            label: LOCAL_DEVICE_HOST_LABEL.to_owned(),
            platforms,
            tools: Some(tools),
            tool_inspection_error: None,
            hub_installed,
            agent_device_installed,
        }
    }

    pub async fn hub_origin(&self) -> Option<String> {
        let mut rt = self.runtime.lock().await;
        if let Some(ref mut hub) = rt.hub {
            if is_child_alive(&mut hub.child) {
                return Some(hub.origin.clone());
            }
            rt.hub = None;
        }
        None
    }

    pub async fn current_ready(&self) -> Option<LocalHostReady> {
        let mut rt = self.runtime.lock().await;
        if let Some(ref mut hub) = rt.hub {
            if is_child_alive(&mut hub.child) {
                return Some(LocalHostReady {
                    origin: hub.origin.clone(),
                    node_path: Some(hub.node_path.clone()),
                    helpers: hub.helpers.clone(),
                });
            }
            rt.hub = None;
        }
        None
    }

    pub async fn current_agent_endpoint(&self) -> Option<AgentDaemonEndpoint> {
        self.runtime.lock().await.agent.clone()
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

    pub async fn ensure_agent_ready<F>(
        &self,
        on_phase: F,
    ) -> Result<LocalHostAgentReady, DeviceError>
    where
        F: Fn(DeviceHostStatus, Option<String>) + Send + Sync,
    {
        let _lock = self.start_lock.lock().await;
        let host = self.ensure_ready_locked(&on_phase).await?;
        if let Some(agent) = self.runtime.lock().await.agent.clone()
            && self.daemon_answers_health(&agent.base_url).await
        {
            return Ok(LocalHostAgentReady { host, agent });
        }

        let node_path = host
            .node_path
            .clone()
            .or_else(resolve_node_executable)
            .ok_or_else(|| {
                DeviceError::host_unavailable(
                    LOCAL_DEVICE_HOST_ID,
                    "Node.js was not found on PATH. Local device support requires Node.js.",
                )
            })?;
        if !is_agent_device_installed(&self.data_dir) {
            let inventory = self.summary().await;
            let detail = device_tool_install_message(
                "agent tools",
                inventory.tools.as_ref().map(|t| &t.agent),
            );
            on_phase(DeviceHostStatus::Installing, Some(detail));
        }
        let agent_tool = ensure_agent_device(&self.data_dir).await?;
        on_phase(DeviceHostStatus::Starting, None);

        let agent = self
            .start_agent_device_daemon(&agent_tool, &node_path)
            .await?;
        prune_old_tool_versions(&self.data_dir, DeviceToolKind::Agent);
        self.runtime.lock().await.agent = Some(agent.clone());
        Ok(LocalHostAgentReady { host, agent })
    }

    pub async fn stop_hub(&self) {
        let _lock = self.start_lock.lock().await;
        let hub = self.runtime.lock().await.hub.take();
        if let Some(mut running) = hub {
            terminate_child_gracefully(&mut running.child, running.pid, HUB_SHUTDOWN_GRACE).await;
            let _ = tokio::fs::remove_file(self.hub_state_path()).await;
            tracing::info!(pid = running.pid, "Stopped idle device hub");
        }
    }

    pub async fn stop_agent(&self) {
        let _lock = self.start_lock.lock().await;
        let current = self.runtime.lock().await.agent.take();
        self.stop_agent_device_daemon(current.as_ref()).await;
    }

    pub async fn shutdown(&self) {
        let _lock = self.start_lock.lock().await;
        let (hub, agent) = {
            let mut rt = self.runtime.lock().await;
            (rt.hub.take(), rt.agent.take())
        };
        if let Some(mut running) = hub {
            terminate_child_gracefully(&mut running.child, running.pid, HUB_SHUTDOWN_GRACE).await;
            let _ = tokio::fs::remove_file(self.hub_state_path()).await;
        }
        self.stop_agent_device_daemon(agent.as_ref()).await;
    }

    async fn spawn_hub(
        &self,
        hub_tool: &DeviceToolPaths,
        node_path: &Path,
    ) -> Result<RunningHub, DeviceError> {
        reap_stale_hub(&self.hub_state_path()).await;
        let state_dir = agent_device_state_dir(&self.data_dir);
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

        let mut cmd = Command::new(node_path);
        use goat2_engine_api::spawn_guard::NoConsoleWindow;
        cmd.no_console_window();
        goat2_engine_api::process::scrub_host_runtime_env(cmd.as_std_mut());
        cmd.args(&args)
            .envs(super::android_env::device_host_env_overrides_os());
        if let Some(sdk) = super::android_env::find_android_sdk()
            && let Some(emulator) = sdk.emulator
        {
            let mut cameras = Vec::new();
            let emulated = regex::Regex::new(r"\bemulated\b").expect("valid regex");
            let imagefile = regex::Regex::new(r"\bimagefile\b").expect("valid regex");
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
                        && emulated.is_match(&help)
                        && !imagefile.is_match(&help)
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
            cmd.env(
                "EXPO_DEVICE_HUB_EMULATOR_EXTRA_ARGS",
                super::android_env::build_emulator_extra_args(
                    existing.as_deref(),
                    cfg!(any(target_os = "macos", windows)),
                    headless,
                    version,
                    &cameras,
                ),
            );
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

        let mut child =
            goat2_engine_api::spawn_guard::spawn_locked(|| cmd.spawn()).map_err(|err| {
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
            return Err(err);
        }

        let record = HubStateRecord {
            pid,
            port,
            entry_path: entry_str,
            version: Some(device_hub_version().to_owned()),
        };
        let _ = write_hub_state_record(&self.hub_state_path(), &record).await;
        tracing::info!(pid, port, "Device hub started");

        Ok(RunningHub {
            child,
            pid,
            origin,
            node_path: node_path.to_path_buf(),
            version: device_hub_version().to_owned(),
            helpers: resolve_helper_paths(hub_tool),
        })
    }

    async fn start_agent_device_daemon(
        &self,
        agent_tool: &DeviceToolPaths,
        node_path: &Path,
    ) -> Result<AgentDaemonEndpoint, DeviceError> {
        let state_dir = agent_device_state_dir(&self.data_dir);
        let _ = tokio::fs::create_dir_all(&state_dir).await;
        let daemon_path = self.daemon_file_path();

        if let Some(existing) = read_daemon_file(&daemon_path).await {
            let base_url = format!("http://127.0.0.1:{}", existing.http_port);
            let alive = self.daemon_answers_health(&base_url).await;
            if alive {
                // Retire inherited or version-mismatched daemons cleanly (including retained XCTest
                // runners) rather than adopting orphaned state from a previous host run.
                let mut stop_versions: Vec<&str> = Vec::new();
                if let Some(ref v) = existing.version {
                    stop_versions.push(v.as_str());
                }
                stop_versions.push(agent_device_version());
                let stop_entry = installed_agent_device_entry(&self.data_dir, &stop_versions)
                    .unwrap_or_else(|| agent_tool.entry_path.clone());
                tracing::info!(
                    pid = ?existing.pid,
                    version = ?existing.version,
                    "Retiring inherited agent-device daemon before starting a fresh instance"
                );
                let stopped =
                    stop_daemon_with_clean_fallback(node_path, &stop_entry, &state_dir).await;
                if !stopped && self.daemon_answers_health(&base_url).await {
                    return Err(DeviceError::host_unavailable(
                        LOCAL_DEVICE_HOST_ID,
                        "Could not retire the previous agent-device daemon cleanly; leaving its record intact to avoid orphaning runners.",
                    ));
                }
            }
            let _ = tokio::fs::remove_file(&daemon_path).await;
        }

        let mut cmd = Command::new(node_path);
        use goat2_engine_api::spawn_guard::NoConsoleWindow;
        cmd.no_console_window();
        goat2_engine_api::process::scrub_host_runtime_env(cmd.as_std_mut());
        cmd.arg(&agent_tool.entry_path)
            .args(["devices", "--json"])
            .envs(device_host_env_overrides())
            .env("AGENT_DEVICE_STATE_DIR", &state_dir)
            .env("AGENT_DEVICE_DAEMON_SERVER_MODE", "http")
            .env("AGENT_DEVICE_DAEMON_IDLE_TIMEOUT_MS", "0")
            .env("AGENT_DEVICE_NO_UPDATE_NOTIFIER", "1")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .stdin(Stdio::null())
            .kill_on_drop(true);

        let run_result = tokio::time::timeout(
            DAEMON_READY_TIMEOUT,
            goat2_engine_api::spawn_guard::tokio_output(&mut cmd),
        )
        .await;
        if let Some(started) = read_daemon_file(&daemon_path).await {
            let base_url = format!("http://127.0.0.1:{}", started.http_port);
            let ok = matches!(&run_result, Ok(Ok(out)) if out.status.success());
            if ok || self.daemon_answers_health(&base_url).await {
                return Ok(to_endpoint(started, agent_tool, node_path));
            }
        }

        match run_result {
            Err(_) => {
                return Err(DeviceError::host_unavailable(
                    LOCAL_DEVICE_HOST_ID,
                    format!(
                        "Agent tools did not start within {} ms.",
                        DAEMON_READY_TIMEOUT.as_millis()
                    ),
                ));
            }
            Ok(Err(err)) => {
                return Err(DeviceError::host_unavailable(
                    LOCAL_DEVICE_HOST_ID,
                    format!("Failed starting agent tools: {err}"),
                ));
            }
            Ok(Ok(output)) if !output.status.success() => {
                let stderr = String::from_utf8_lossy(&output.stderr);
                let detail = stderr.trim();
                return Err(DeviceError::host_unavailable(
                    LOCAL_DEVICE_HOST_ID,
                    format!(
                        "agent-device failed to start (exit {:?}){}",
                        output.status.code(),
                        if detail.is_empty() {
                            String::new()
                        } else {
                            format!(": {}", detail.chars().take(300).collect::<String>())
                        }
                    ),
                ));
            }
            Ok(Ok(_)) => {}
        }

        let deadline = Instant::now() + DAEMON_READY_TIMEOUT;
        loop {
            if let Some(file) = read_daemon_file(&daemon_path).await {
                let base_url = format!("http://127.0.0.1:{}", file.http_port);
                if self.daemon_answers_health(&base_url).await {
                    return Ok(to_endpoint(file, agent_tool, node_path));
                }
            }
            if Instant::now() >= deadline {
                return Err(DeviceError::host_unavailable(
                    LOCAL_DEVICE_HOST_ID,
                    format!(
                        "Agent tools did not publish a healthy daemon within {} ms.",
                        DAEMON_READY_TIMEOUT.as_millis()
                    ),
                ));
            }
            tokio::time::sleep(DAEMON_POLL_INTERVAL).await;
        }
    }

    async fn daemon_answers_health(&self, base_url: &str) -> bool {
        let url = format!("{base_url}/health");
        matches!(
            tokio::time::timeout(DAEMON_HEALTH_TIMEOUT, self.http.get(&url).send()).await,
            Ok(Ok(resp)) if resp.status().is_success()
        )
    }

    async fn stop_agent_device_daemon(&self, running: Option<&AgentDaemonEndpoint>) {
        let state_dir = agent_device_state_dir(&self.data_dir);
        let daemon_path = self.daemon_file_path();

        let (entry_path, node_path) = if let Some(agent) = running {
            (agent.entry_path.clone(), agent.node_path.clone())
        } else {
            if !daemon_path.is_file() {
                return;
            }
            let recorded = read_daemon_file(&daemon_path).await;
            if let Some(ref rec) = recorded
                && let Some(pid) = rec.pid
                && !is_pid_alive(pid)
            {
                let _ = tokio::fs::remove_file(&daemon_path).await;
                return;
            }
            let mut versions: Vec<&str> = Vec::new();
            if let Some(ref rec) = recorded
                && let Some(ref v) = rec.version
            {
                versions.push(v.as_str());
            }
            versions.push(agent_device_version());
            let Some(entry) = installed_agent_device_entry(&self.data_dir, &versions) else {
                return;
            };
            let Some(node) = resolve_node_executable() else {
                return;
            };
            (entry, node)
        };

        let _ = stop_daemon_with_clean_fallback(&node_path, &entry_path, &state_dir).await;
    }
}

async fn stop_daemon_with_clean_fallback(
    node_path: &Path,
    entry_path: &Path,
    state_dir: &Path,
) -> bool {
    if run_daemon_stop(node_path, entry_path, state_dir, true).await {
        return true;
    }
    if run_daemon_stop(node_path, entry_path, state_dir, false).await {
        tracing::warn!("agent-device runner cleanup did not finish; its daemon stopped without it");
        true
    } else {
        tracing::warn!(
            "agent-device did not stop cleanly; its daemon and runners may still be running"
        );
        false
    }
}

fn to_endpoint(
    file: AgentDeviceDaemonFile,
    agent_tool: &DeviceToolPaths,
    node_path: &Path,
) -> AgentDaemonEndpoint {
    AgentDaemonEndpoint {
        base_url: format!("http://127.0.0.1:{}", file.http_port),
        token: file.token,
        entry_path: agent_tool.entry_path.clone(),
        node_path: node_path.to_path_buf(),
        version: file.version,
        pid: file.pid,
    }
}

async fn run_daemon_stop(
    node_path: &Path,
    entry_path: &Path,
    state_dir: &Path,
    clean: bool,
) -> bool {
    let mut cmd = Command::new(node_path);
    use goat2_engine_api::spawn_guard::NoConsoleWindow;
    cmd.no_console_window();
    goat2_engine_api::process::scrub_host_runtime_env(cmd.as_std_mut());
    cmd.arg(entry_path).args(["daemon", "stop"]);
    if clean {
        cmd.arg("--clean");
    }
    cmd.arg("--state-dir")
        .arg(state_dir)
        .envs(device_host_env_overrides())
        .env("AGENT_DEVICE_NO_UPDATE_NOTIFIER", "1")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .stdin(Stdio::null())
        .kill_on_drop(true);
    let status = goat2_engine_api::spawn_guard::tokio_status(&mut cmd);
    matches!(
        tokio::time::timeout(DAEMON_STOP_TIMEOUT, status).await,
        Ok(Ok(status)) if status.success()
    )
}

async fn emulator_probe(emulator: &Path, arg: &str) -> Option<std::process::Output> {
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

    #[tokio::test]
    async fn hub_state_record_roundtrip_and_stale_reap_removes_dead_pid() {
        let tmp = tempfile::tempdir().unwrap();
        let state_path = tmp
            .path()
            .join("device")
            .join("agent-device")
            .join("hub.json");
        let rec = HubStateRecord {
            pid: 999_999_999,
            port: 41234,
            entry_path: "/nonexistent/expo-device-hub/cli.mjs".to_owned(),
            version: Some("0.19.1".to_owned()),
        };
        write_hub_state_record(&state_path, &rec).await.unwrap();
        assert_eq!(read_hub_state_record(&state_path).await.unwrap(), rec);
        reap_stale_hub(&state_path).await;
        assert!(!state_path.exists());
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
