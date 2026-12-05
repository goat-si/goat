//! Lifecycle and authenticated loopback transport for the physical iOS bridge.
use super::*;
use async_trait::async_trait;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use rand::RngCore;
use reqwest::Method;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    process::Stdio,
    sync::{
        Mutex as StdMutex,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, BufReader},
    process::{Child, Command},
    sync::Mutex,
};
use uuid::Uuid;

pub const PYMOBILEDEVICE3_PIN: &str = "pymobiledevice3==11.69.1";
pub const PMD_PYTCP_PIN: &str = "pmd-pytcp==0.3.9";
pub const PILLOW_PIN: &str = "pillow==11.2.1";
pub const PYAV_PIN: &str = "av==14.3.0";
pub const EMBEDDED_BRIDGE_SCRIPT: &str = include_str!("bridge_script.py");
pub const MIN_PYTHON_MINOR: u32 = 10;
pub const SIDECAR_READY_MAX_BYTES: usize = 4096;
pub const SIDECAR_READY_TIMEOUT: Duration = Duration::from_secs(15);

fn unavailable(message: &str) -> PhysicalIosError {
    PhysicalIosError::SidecarUnavailable(message.into())
}
fn random_secret() -> String {
    let mut b = [0u8; 32];
    rand::rng().fill_bytes(&mut b);
    URL_SAFE_NO_PAD.encode(b)
}
fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

pub struct UsbmuxdStatus {
    pub available: bool,
    pub transport_hint: &'static str,
    pub diagnostic: String,
}
pub fn detect_usbmuxd() -> UsbmuxdStatus {
    #[cfg(windows)]
    let available = std::net::TcpStream::connect_timeout(
        &([127, 0, 0, 1], 27015).into(),
        Duration::from_millis(300),
    )
    .is_ok();
    #[cfg(not(windows))]
    let available = Path::new("/var/run/usbmuxd").exists();
    #[cfg(windows)]
    let (transport_hint, missing) = (
        "tcp",
        "Apple Mobile Device Support / classic iTunes Win64 (127.0.0.1:27015) is required for USB and Windows Wi-Fi usbmuxd discovery",
    );
    #[cfg(not(windows))]
    let (transport_hint, missing) = ("unix", "usbmuxd socket /var/run/usbmuxd is unavailable");
    UsbmuxdStatus {
        available,
        transport_hint,
        diagnostic: if available {
            "usbmuxd available".into()
        } else {
            missing.into()
        },
    }
}

pub struct SidecarTokenFile {
    pub run_dir: PathBuf,
    pub path: PathBuf,
    pub token: String,
}
impl SidecarTokenFile {
    pub fn new(tools_dir: &Path) -> Result<Self, PhysicalIosError> {
        fs::create_dir_all(tools_dir)
            .map_err(|_| unavailable("Cannot prepare sidecar directory"))?;
        let run_dir = tools_dir.join(format!("run-{}", Uuid::new_v4()));
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder
            .create(&run_dir)
            .map_err(|_| unavailable("Cannot create private sidecar directory"))?;
        let path = run_dir.join("token");
        let result = (|| {
            let meta = fs::symlink_metadata(&run_dir)
                .map_err(|_| unavailable("Cannot inspect sidecar directory"))?;
            if meta.file_type().is_symlink() || !meta.is_dir() {
                return Err(unavailable("Invalid sidecar directory"));
            }
            goat2_host_kit::staging::make_staging_private(&run_dir)
                .map_err(|_| unavailable("Cannot secure sidecar directory"))?;
            let token = random_secret();
            let mut options = OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
            }
            let mut f = options
                .open(&path)
                .map_err(|_| unavailable("Cannot create sidecar token"))?;
            f.write_all(token.as_bytes())
                .and_then(|_| f.flush())
                .map_err(|_| unavailable("Cannot write sidecar token"))?;
            Ok(token)
        })();
        result
            .map(|token| Self {
                run_dir: run_dir.clone(),
                path: path.clone(),
                token,
            })
            .inspect_err(|_| {
                let _ = fs::remove_file(&path);
                let _ = fs::remove_dir(&run_dir);
            })
    }
}
impl Drop for SidecarTokenFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
        let _ = fs::remove_dir(&self.run_dir);
    }
}

pub fn parse_ready_line(line: &str, expected_nonce: &str) -> Result<u16, PhysicalIosError> {
    let err = || unavailable("Invalid sidecar ready message");
    if line.len() > SIDECAR_READY_MAX_BYTES {
        return Err(err());
    }
    let v: Value = serde_json::from_str(line).map_err(|_| err())?;
    let port = v
        .get("port")
        .and_then(Value::as_u64)
        .and_then(|p| u16::try_from(p).ok())
        .filter(|p| *p != 0);
    let nonce_ok = crate::http_guard::constant_time_token_eq(
        v.get("nonce").and_then(Value::as_str).unwrap_or(""),
        expected_nonce,
    );
    if v.get("v").and_then(Value::as_u64) != Some(1)
        || v.get("ready").and_then(Value::as_bool) != Some(true)
        || !nonce_ok
    {
        return Err(err());
    }
    port.ok_or_else(err)
}

#[derive(Clone, Debug)]
pub struct SidecarConfig {
    pub data_dir: PathBuf,
    pub install_mjpeg_fallback: bool,
    pub python_override: Option<PathBuf>,
    pub script_override: Option<PathBuf>,
    pub extra_env: Vec<(String, String)>,
}
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct ForegroundWire {
    bundle_id: Option<String>,
    locked: bool,
    incoming_call_detected: bool,
    top_banner_detected: bool,
}
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct DevicesWire {
    devices: Vec<PhysicalDeviceInfo>,
}
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct AppsWire {
    apps: Vec<InstalledAppInfo>,
}
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct PairWifiWire {
    udid: String,
    paired: bool,
    address: Option<String>,
}
struct Running {
    child: Child,
    token: SidecarTokenFile,
    port: u16,
}
impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.child.start_kill();
    }
}
#[derive(Default)]
struct SpawnGate {
    sealed: bool,
    next_id: u64,
    starting: HashMap<u64, Child>,
}
pub struct SidecarBackend {
    config: SidecarConfig,
    client: reqwest::Client,
    running: Mutex<Option<Running>>,
    spawn_gate: StdMutex<SpawnGate>,
    stop_epoch: AtomicU64,
    stop_tx: tokio::sync::watch::Sender<u64>,
    wifi_hosts: StdMutex<HashMap<String, String>>,
    #[cfg(test)]
    pre_spawn_barrier: Option<(Arc<tokio::sync::Notify>, Arc<tokio::sync::Notify>)>,
}
fn venv_python(dir: &Path) -> PathBuf {
    if cfg!(windows) {
        dir.join("Scripts/python.exe")
    } else {
        dir.join("bin/python")
    }
}

/// Dependency-only manifest; bridge script updates do not invalidate the venv.
fn deps_manifest(install_mjpeg_fallback: bool) -> serde_json::Value {
    serde_json::json!({
        "pymobiledevice3": PYMOBILEDEVICE3_PIN,
        "pmd-pytcp": PMD_PYTCP_PIN,
        "pillow": PILLOW_PIN,
        "av": if install_mjpeg_fallback { Some(PYAV_PIN) } else { None },
    })
}

pub fn is_sidecar_venv_installed(data_dir: &Path, install_mjpeg_fallback: bool) -> bool {
    let venv = data_dir.join("tools/physical-ios/venv");
    venv_python(&venv).is_file()
        && fs::read(venv.join("manifest.json"))
            .ok()
            .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
            .as_ref()
            == Some(&deps_manifest(install_mjpeg_fallback))
}

struct InstallLock(PathBuf);
impl Drop for InstallLock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}
async fn kill_and_reap(child: &mut Child) {
    let _ = child.kill().await;
    let _ = child.wait().await;
}
impl SidecarBackend {
    pub fn new(config: SidecarConfig) -> Result<Self, PhysicalIosError> {
        let client = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .tcp_nodelay(true)
            .timeout(Duration::from_secs(30))
            .build()
            .map_err(|_| unavailable("Cannot initialize sidecar client"))?;
        Ok(Self {
            config,
            client,
            running: Mutex::new(None),
            spawn_gate: StdMutex::new(SpawnGate::default()),
            stop_epoch: AtomicU64::new(0),
            stop_tx: tokio::sync::watch::channel(0).0,
            wifi_hosts: StdMutex::new(HashMap::new()),
            #[cfg(test)]
            pre_spawn_barrier: None,
        })
    }
    #[cfg(test)]
    pub(crate) fn with_pre_spawn_barrier(
        mut self,
        entered: Arc<tokio::sync::Notify>,
        release: Arc<tokio::sync::Notify>,
    ) -> Self {
        self.pre_spawn_barrier = Some((entered, release));
        self
    }
    fn spawn_gated(
        &self,
        cmd: &mut Command,
        start_epoch: u64,
        err_msg: &str,
    ) -> Result<Child, PhysicalIosError> {
        let gate = self.spawn_gate.lock().unwrap_or_else(|p| p.into_inner());
        if gate.sealed || self.stop_epoch.load(Ordering::Acquire) != start_epoch {
            return Err(unavailable("Sidecar stopped during startup"));
        }
        goat2_engine_api::spawn_guard::spawn_locked(|| cmd.spawn())
            .map_err(|_| unavailable(err_msg))
    }
    async fn run_cancellable(
        &self,
        cmd: &mut Command,
        start_epoch: u64,
        rx: &mut tokio::sync::watch::Receiver<u64>,
    ) -> Result<std::process::ExitStatus, PhysicalIosError> {
        goat2_engine_api::process::scrub_host_runtime_env(cmd.as_std_mut());
        cmd.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        let mut child = self.spawn_gated(cmd, start_epoch, "Sidecar installer could not start")?;
        tokio::select! {
            biased;
            _ = rx.changed() => { kill_and_reap(&mut child).await; Err(unavailable("Sidecar stopped during startup")) }
            status = child.wait() => status.map_err(|_| unavailable("Sidecar installer failed")),
        }
    }
    async fn execute(
        &self,
        cmd: &mut Command,
        start_epoch: u64,
        rx: &mut tokio::sync::watch::Receiver<u64>,
    ) -> Result<(), PhysicalIosError> {
        if self.run_cancellable(cmd, start_epoch, rx).await?.success() {
            Ok(())
        } else {
            Err(unavailable("Sidecar installation failed"))
        }
    }
    fn tools_dir(&self) -> PathBuf {
        self.config.data_dir.join("tools/physical-ios")
    }
    pub fn is_venv_installed(&self) -> bool {
        is_sidecar_venv_installed(&self.config.data_dir, self.config.install_mjpeg_fallback)
    }
    pub fn ensure_bridge_script(&self) -> Result<PathBuf, PhysicalIosError> {
        let dir = self.tools_dir();
        fs::create_dir_all(&dir).map_err(|_| unavailable("Cannot prepare sidecar directory"))?;
        let script = dir.join("bridge_script.py");
        let want = digest(EMBEDDED_BRIDGE_SCRIPT.as_bytes());
        if fs::read(&script).ok().map(|b| digest(&b)).as_deref() == Some(want.as_str()) {
            return Ok(script);
        }
        let temp = dir.join(format!(".bridge-{}", Uuid::new_v4()));
        fs::write(&temp, EMBEDDED_BRIDGE_SCRIPT)
            .map_err(|_| unavailable("Cannot write bridge script"))?;
        if fs::read(&temp).map(|v| digest(&v)).ok().as_deref() != Some(want.as_str()) {
            let _ = fs::remove_file(&temp);
            return Err(unavailable("Bridge script verification failed"));
        }
        #[cfg(windows)]
        if script.exists() {
            let _ = fs::remove_file(&script);
        }
        fs::rename(&temp, &script).map_err(|_| unavailable("Cannot publish bridge script"))?;
        Ok(script)
    }
    pub async fn ensure_installed(&self) -> Result<PathBuf, PhysicalIosError> {
        let mut rx = self.stop_tx.subscribe();
        self.ensure_installed_cancellable(&mut rx).await
    }
    async fn ensure_installed_cancellable(
        &self,
        rx: &mut tokio::sync::watch::Receiver<u64>,
    ) -> Result<PathBuf, PhysicalIosError> {
        if rx.has_changed().unwrap_or(true) {
            return Err(unavailable("Sidecar stopped during startup"));
        }
        let dir = self.tools_dir();
        fs::create_dir_all(&dir).map_err(|_| unavailable("Cannot prepare sidecar directory"))?;
        let lock_path = dir.join(".install.lock");
        // Recover only clearly stale locks (>30m old) without breaking active installers.
        if let Ok(meta) = fs::metadata(&lock_path)
            && let Ok(modified) = meta.modified()
            && modified
                .elapsed()
                .is_ok_and(|age| age > Duration::from_secs(30 * 60))
        {
            let _ = fs::remove_file(&lock_path);
        }
        let mut lock = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&lock_path)
            .map_err(|_| unavailable("Sidecar installation is locked"))?;
        let _guard = InstallLock(lock_path);
        writeln!(lock, "{}", std::process::id())
            .map_err(|_| unavailable("Cannot write installer lock"))?;
        let venv = dir.join("venv");
        let manifest = deps_manifest(self.config.install_mjpeg_fallback);
        let valid = self.is_venv_installed();
        if !valid {
            let stage = dir.join(format!(".venv-staging-{}", Uuid::new_v4()));
            let result = self.install_venv(&stage, &manifest, rx).await;
            if let Err(e) = result {
                let _ = fs::remove_dir_all(&stage);
                return Err(e);
            }
            // Atomically replace any mismatched/outdated venv without breaking existing installs.
            let backup = if venv.exists() {
                let old = dir.join(format!(".venv-old-{}", Uuid::new_v4()));
                fs::rename(&venv, &old)
                    .map_err(|_| unavailable("Cannot rotate outdated sidecar environment"))?;
                Some(old)
            } else {
                None
            };
            if fs::rename(&stage, &venv).is_err() {
                if let Some(old) = backup {
                    let _ = fs::rename(&old, &venv);
                }
                let _ = fs::remove_dir_all(&stage);
                return Err(unavailable("Cannot publish sidecar environment"));
            }
            if let Some(old) = backup {
                let _ = fs::remove_dir_all(&old);
            }
        }
        self.ensure_bridge_script()?;
        Ok(venv_python(&venv))
    }
    async fn install_venv(
        &self,
        stage: &Path,
        manifest: &serde_json::Value,
        rx: &mut tokio::sync::watch::Receiver<u64>,
    ) -> Result<(), PhysicalIosError> {
        if rx.has_changed().unwrap_or(true) {
            return Err(unavailable("Sidecar stopped during startup"));
        }
        let start_epoch = *rx.borrow();
        let mut selected = None;
        for name in if cfg!(windows) {
            vec!["python", "py"]
        } else {
            vec!["python3", "python"]
        } {
            let mut check = Command::new(name);
            check.args([
                "-c",
                "import sys; sys.exit(0 if sys.version_info >= (3,10) else 1)",
            ]);
            let status = self.run_cancellable(&mut check, start_epoch, rx).await;
            if *rx.borrow() != start_epoch {
                return Err(unavailable("Sidecar stopped during startup"));
            }
            if status.is_ok_and(|s| s.success()) {
                selected = Some(name);
                break;
            }
        }
        let used_uv = if let Some(python) = selected {
            let mut cmd = Command::new(python);
            cmd.args(["-m", "venv"]).arg(stage);
            self.execute(&mut cmd, start_epoch, rx).await?;
            false
        } else {
            let mut probe = Command::new("uv");
            probe.arg("--version");
            let status = self.run_cancellable(&mut probe, start_epoch, rx).await;
            if *rx.borrow() != start_epoch {
                return Err(unavailable("Sidecar stopped during startup"));
            }
            if !status.is_ok_and(|s| s.success()) {
                return Err(unavailable("Compatible Python 3.10+ or uv not found"));
            }
            let mut cmd = Command::new("uv");
            cmd.args(["venv", "--no-python-downloads", "--python", ">=3.10"])
                .arg(stage);
            self.execute(&mut cmd, start_epoch, rx).await?;
            true
        };
        let mut pip = if used_uv {
            let mut c = Command::new("uv");
            c.args(["pip", "install", "--python"])
                .arg(venv_python(stage));
            c
        } else {
            let mut c = Command::new(venv_python(stage));
            c.args(["-m", "pip", "install"]);
            c
        };
        pip.args([PYMOBILEDEVICE3_PIN, PMD_PYTCP_PIN, PILLOW_PIN]);
        if self.config.install_mjpeg_fallback {
            pip.arg(PYAV_PIN);
        }
        self.execute(&mut pip, start_epoch, rx).await?;
        fs::write(
            stage.join("manifest.json"),
            serde_json::to_vec(manifest)
                .map_err(|_| unavailable("Cannot serialize sidecar manifest"))?,
        )
        .map_err(|_| unavailable("Cannot write sidecar manifest"))?;
        Ok(())
    }
    async fn ensure_running(&self) -> Result<(u16, String), PhysicalIosError> {
        let mut rx = self.stop_tx.subscribe();
        let start_epoch = *rx.borrow_and_update();
        let mut guard = self.running.lock().await;
        if let Some(r) = guard.as_mut()
            && r.child
                .try_wait()
                .map_err(|_| unavailable("Cannot inspect sidecar"))?
                .is_none()
        {
            return Ok((r.port, r.token.token.clone()));
        }
        *guard = None;
        drop(guard);
        if self
            .spawn_gate
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .sealed
        {
            return Err(unavailable("Sidecar shut down"));
        }
        let python = match &self.config.python_override {
            Some(p) => p.clone(),
            None => self.ensure_installed_cancellable(&mut rx).await?,
        };
        #[cfg(test)]
        if let Some((entered, release)) = &self.pre_spawn_barrier {
            entered.notify_one();
            release.notified().await;
        }
        let script = self
            .config
            .script_override
            .clone()
            .unwrap_or_else(|| self.tools_dir().join("bridge_script.py"));
        let token = SidecarTokenFile::new(&self.tools_dir())?;
        let nonce = random_secret();
        let mut cmd = Command::new(python);
        goat2_engine_api::process::scrub_host_runtime_env(cmd.as_std_mut());
        cmd.arg("-u")
            .arg(script)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        for (k, v) in &self.config.extra_env {
            cmd.env(k, v);
        }
        cmd.env("GOAT_PHYSICAL_IOS_TOKEN_FILE", &token.path)
            .env("GOAT_PHYSICAL_IOS_READY_NONCE", &nonce);
        let (start_id, stdout, stderr) = {
            let mut gate = self.spawn_gate.lock().unwrap_or_else(|p| p.into_inner());
            if gate.sealed || self.stop_epoch.load(Ordering::Acquire) != start_epoch {
                return Err(unavailable("Sidecar stopped during startup"));
            }
            let mut child = goat2_engine_api::spawn_guard::spawn_locked(|| cmd.spawn())
                .map_err(|_| unavailable("Cannot start sidecar"))?;
            let stdout = child
                .stdout
                .take()
                .ok_or_else(|| unavailable("Cannot read sidecar readiness"))?;
            let stderr = child.stderr.take();
            let id = gate.next_id;
            gate.next_id = gate.next_id.wrapping_add(1);
            gate.starting.insert(id, child);
            (id, stdout, stderr)
        };
        if let Some(mut stderr) = stderr {
            tokio::spawn(async move {
                let _ = tokio::io::copy(&mut stderr, &mut tokio::io::sink()).await;
            });
        }
        let mut reader = BufReader::new(stdout);
        let mut line = Vec::new();
        let read = tokio::select! {
            biased;
            _ = rx.changed() => { self.abort_starting(start_id).await; return Err(unavailable("Sidecar stopped during startup")); }
            read = tokio::time::timeout(SIDECAR_READY_TIMEOUT, async {
                (&mut reader)
                    .take((SIDECAR_READY_MAX_BYTES + 1) as u64)
                    .read_until(b'\n', &mut line)
                    .await
            }) => read,
        };
        if !matches!(read, Ok(Ok(n)) if n > 0) || line.last() != Some(&b'\n') {
            self.abort_starting(start_id).await;
            return Err(unavailable("Sidecar readiness timed out or was invalid"));
        }
        let Some(port) = std::str::from_utf8(&line)
            .ok()
            .and_then(|s| parse_ready_line(s, &nonce).ok())
        else {
            self.abort_starting(start_id).await;
            return Err(unavailable("Invalid sidecar ready message"));
        };
        tokio::spawn(async move {
            let _ = tokio::io::copy(&mut reader, &mut tokio::io::sink()).await;
        });
        let healthy = tokio::select! {
            biased;
            _ = rx.changed() => { self.abort_starting(start_id).await; return Err(unavailable("Sidecar stopped during startup")); }
            r = self.client.get(format!("http://127.0.0.1:{port}/healthz")).bearer_auth(&token.token).timeout(SIDECAR_READY_TIMEOUT).send() => r.is_ok_and(|r| r.status().is_success()),
        };
        if !healthy {
            self.abort_starting(start_id).await;
            return Err(unavailable("Sidecar health check failed"));
        }
        let mut guard = self.running.lock().await;
        let (child, stopped) = {
            let mut gate = self.spawn_gate.lock().unwrap_or_else(|p| p.into_inner());
            let stopped = gate.sealed || self.stop_epoch.load(Ordering::Acquire) != start_epoch;
            (gate.starting.remove(&start_id), stopped)
        };
        let Some(mut child) = child else {
            return Err(unavailable("Sidecar stopped during startup"));
        };
        if stopped {
            kill_and_reap(&mut child).await;
            return Err(unavailable("Sidecar stopped during startup"));
        }
        if let Some(r) = guard.as_mut()
            && r.child
                .try_wait()
                .map_err(|_| unavailable("Cannot inspect sidecar"))?
                .is_none()
        {
            let result = (r.port, r.token.token.clone());
            kill_and_reap(&mut child).await;
            return Ok(result);
        }
        let result = (port, token.token.clone());
        *guard = Some(Running { child, token, port });
        Ok(result)
    }
    async fn abort_starting(&self, id: u64) {
        let child = self
            .spawn_gate
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .starting
            .remove(&id);
        if let Some(mut child) = child {
            kill_and_reap(&mut child).await;
        }
    }
    async fn request(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<serde_json::Value>,
    ) -> Result<reqwest::Response, PhysicalIosError> {
        let (port, token) = self.ensure_running().await?;
        let mut req = self
            .client
            .request(method, format!("http://127.0.0.1:{port}{path}"))
            .bearer_auth(token);
        // Rehydrate stored LAN wifi_host on every device request so sidecar restarts never drop LAN routing.
        if let Some(udid) = path
            .strip_prefix("/devices/")
            .and_then(|rest| rest.split('/').next())
            && let Some(host) = self.wifi_hosts.lock().unwrap().get(udid).cloned()
        {
            req = req.header("x-goat-wifi-host", host);
        }
        if let Some(body) = body {
            req = req.json(&body);
        }
        let response = req.send().await.map_err(|e| {
            if e.is_timeout() {
                PhysicalIosError::Timeout
            } else {
                unavailable("Sidecar request failed")
            }
        })?;
        if response.status().is_success() {
            return Ok(response);
        }
        let code = response
            .json::<serde_json::Value>()
            .await
            .ok()
            .and_then(|v| v.get("code").and_then(|c| c.as_str()).map(str::to_owned))
            .unwrap_or_default();
        use PhysicalIosError as E;
        Err(match code.as_str() {
            "not_found" => E::NotFound,
            "invalid_input" | "invalid_request" => E::InvalidInput("Invalid input".into()),
            "unauthorized" => E::Unauthorized,
            "forbidden" => E::Forbidden,
            "operator_only" => E::OperatorOnly,
            "control_disabled" => E::ControlDisabled,
            "device_paused" => E::DevicePaused,
            "blocked_bundle" => E::BlockedBundle,
            "device_locked" => E::DeviceLocked,
            "foreground_unknown" => E::ForegroundUnknown,
            "incoming_call_active" => E::IncomingCallActive,
            "stale_screen" => E::StaleScreen,
            "control_lock_held" => E::ControlLockHeld,
            "unsupported_ios_version" => E::UnsupportedIosVersion,
            "sensor_conflict_9022" => E::SensorConflict9022,
            "remote_vpn_blocked" => E::RemoteVpnBlocked,
            "sidecar_unavailable" => unavailable("Sidecar unavailable"),
            "timeout" => E::Timeout,
            _ => E::UpstreamError("Sidecar request failed".into()),
        })
    }
    async fn json<T: DeserializeOwned>(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<serde_json::Value>,
    ) -> Result<T, PhysicalIosError> {
        self.request(method, path, body)
            .await?
            .json()
            .await
            .map_err(|_| PhysicalIosError::UpstreamError("Invalid sidecar response".into()))
    }
    fn device_path(udid: &str, action: &str) -> Result<String, PhysicalIosError> {
        Ok(format!("/devices/{}/{action}", validate_udid(udid)?))
    }
    fn bump_stop_epoch(&self) {
        let next = self
            .stop_epoch
            .fetch_add(1, Ordering::AcqRel)
            .wrapping_add(1);
        self.stop_tx.send_replace(next);
    }
    async fn post_options<I: serde::Serialize, O: DeserializeOwned>(
        &self,
        udid: &str,
        action: &str,
        options: I,
    ) -> Result<O, PhysicalIosError> {
        let body = serde_json::to_value(options)
            .map_err(|_| PhysicalIosError::InvalidInput("Invalid options".into()))?;
        self.json(Method::POST, &Self::device_path(udid, action)?, Some(body))
            .await
    }
    async fn get_device_json<O: DeserializeOwned>(
        &self,
        udid: &str,
        action: &str,
    ) -> Result<O, PhysicalIosError> {
        self.json(Method::GET, &Self::device_path(udid, action)?, None)
            .await
    }
    async fn post_device(
        &self,
        udid: &str,
        action: &str,
        body: Option<Value>,
    ) -> Result<(), PhysicalIosError> {
        self.request(Method::POST, &Self::device_path(udid, action)?, body)
            .await?;
        Ok(())
    }
    async fn ws(&self, udid: &str, action: &str) -> Result<SidecarWsEndpoint, PhysicalIosError> {
        let canonical = validate_udid(udid)?;
        let path = Self::device_path(&canonical, action)?;
        let (port, bearer_token) = self.ensure_running().await?;
        let wifi_host = self.wifi_hosts.lock().unwrap().get(&canonical).cloned();
        Ok(SidecarWsEndpoint {
            url: format!("ws://127.0.0.1:{port}{path}"),
            bearer_token,
            wifi_host,
        })
    }
}

#[async_trait]
impl PhysicalIosBackend for SidecarBackend {
    async fn list_devices(&self) -> Result<Vec<PhysicalDeviceInfo>, PhysicalIosError> {
        let wire: DevicesWire = self.json(reqwest::Method::GET, "/devices", None).await?;
        Ok(wire.devices)
    }
    async fn foreground_state(&self, udid: &str) -> Result<ForegroundState, PhysicalIosError> {
        let w: ForegroundWire = self.get_device_json(udid, "foreground").await?;
        Ok(ForegroundState {
            bundle_id: w.bundle_id,
            locked: w.locked,
            incoming_call_detected: w.incoming_call_detected,
            top_banner_detected: w.top_banner_detected,
        })
    }
    async fn screenshot_png(&self, udid: &str) -> Result<Vec<u8>, PhysicalIosError> {
        Ok(self
            .request(Method::GET, &Self::device_path(udid, "screenshot")?, None)
            .await?
            .bytes()
            .await
            .map_err(|_| PhysicalIosError::UpstreamError("Invalid sidecar response".into()))?
            .to_vec())
    }
    async fn observe(
        &self,
        udid: &str,
        options: ObserveOptions,
    ) -> Result<ObserveResult, PhysicalIosError> {
        self.post_options(udid, "observe", options).await
    }
    async fn wait_stable(
        &self,
        udid: &str,
        options: WaitStableOptions,
    ) -> Result<WaitStableResult, PhysicalIosError> {
        self.post_options(udid, "wait-stable", options).await
    }
    async fn wait_auth(
        &self,
        udid: &str,
        options: WaitAuthOptions,
    ) -> Result<WaitAuthResult, PhysicalIosError> {
        self.post_options(udid, "wait-auth", options).await
    }
    async fn pair_wifi(
        &self,
        udid: &str,
        wifi_host: Option<&str>,
    ) -> Result<PairWifiResult, PhysicalIosError> {
        let canonical = validate_udid(udid)?;
        let validated = wifi_host.map(validate_lan_wifi_host).transpose()?;
        let body = validated.as_ref().map(|host| json!({"wifiHost": host}));
        let wire: PairWifiWire = self
            .json(
                Method::POST,
                &Self::device_path(&canonical, "pair-wifi")?,
                body,
            )
            .await?;
        if wire.paired
            && let Some(addr) = wire.address.as_deref().or(validated.as_deref())
            && validate_lan_wifi_host(addr).is_ok()
        {
            self.wifi_hosts
                .lock()
                .unwrap()
                .insert(canonical, addr.to_owned());
        }
        Ok(PairWifiResult {
            udid: wire.udid,
            paired: wire.paired,
            address: wire.address,
        })
    }
    async fn list_apps(&self, udid: &str) -> Result<Vec<InstalledAppInfo>, PhysicalIosError> {
        Ok(self.get_device_json::<AppsWire>(udid, "apps").await?.apps)
    }
    async fn springboard_icons(
        &self,
        udid: &str,
    ) -> Result<SpringBoardIconState, PhysicalIosError> {
        self.get_device_json(udid, "icons").await
    }
    async fn send_input(
        &self,
        udid: &str,
        command: PhysicalInputCommand,
        control_epoch: u64,
    ) -> Result<(), PhysicalIosError> {
        let command = serde_json::to_value(command)
            .map_err(|_| PhysicalIosError::InvalidInput("Invalid input".into()))?;
        self.post_device(
            udid,
            "input",
            Some(json!({"command": command, "controlEpoch": control_epoch})),
        )
        .await
    }
    async fn launch_app(
        &self,
        udid: &str,
        bundle_id: &str,
        control_epoch: u64,
    ) -> Result<(), PhysicalIosError> {
        let bundle_id = validate_bundle_id(bundle_id)?;
        self.post_device(
            udid,
            "launch",
            Some(json!({"bundleId": bundle_id, "controlEpoch": control_epoch})),
        )
        .await
    }
    async fn revoke_control(&self, udid: &str, epoch: u64) -> Result<(), PhysicalIosError> {
        // Only notify if sidecar is already running; never cold-start a stopped sidecar just to revoke.
        let running_info = {
            let mut guard = self.running.lock().await;
            guard.as_mut().and_then(|r| {
                r.child
                    .try_wait()
                    .ok()
                    .flatten()
                    .is_none()
                    .then(|| (r.port, r.token.token.clone()))
            })
        };
        let Some((port, token)) = running_info else {
            return Ok(());
        };
        let path = Self::device_path(udid, "revoke-control")?;
        let ack = self
            .client
            .post(format!("http://127.0.0.1:{port}{path}"))
            .bearer_auth(token)
            .json(&serde_json::json!({"controlEpoch": epoch}))
            .timeout(Duration::from_secs(2))
            .send()
            .await
            .is_ok_and(|resp| resp.status().is_success());
        if !ack {
            // Fail closed: fence/terminate an unresponsive sidecar so accepted HID work cannot proceed.
            let _ = self.stop_sidecar().await;
            return Err(unavailable(
                "Sidecar failed to acknowledge revocation and was fenced",
            ));
        }
        Ok(())
    }
    async fn ax_elements(&self, udid: &str) -> Result<serde_json::Value, PhysicalIosError> {
        self.get_device_json(udid, "ax").await
    }
    async fn release_hid(&self, udid: &str) -> Result<(), PhysicalIosError> {
        self.post_device(udid, "release-hid", None).await
    }
    async fn stop_media_stream(&self, udid: &str, stop_all: bool) -> Result<(), PhysicalIosError> {
        self.post_device(
            udid,
            "stop-media-stream",
            Some(json!({"stopAll": stop_all})),
        )
        .await
    }
    async fn close_tunnel(&self, udid: &str) -> Result<(), PhysicalIosError> {
        self.post_device(udid, "close-tunnel", None).await
    }
    fn seal_shutdown(&self) {
        let mut gate = self.spawn_gate.lock().unwrap_or_else(|p| p.into_inner());
        gate.sealed = true;
        self.bump_stop_epoch();
        for child in gate.starting.values_mut() {
            let _ = child.start_kill();
        }
    }
    async fn stop_sidecar(&self) -> Result<(), PhysicalIosError> {
        self.bump_stop_epoch();
        let starting: Vec<Child> = {
            let mut gate = self.spawn_gate.lock().unwrap_or_else(|p| p.into_inner());
            gate.starting.drain().map(|(_, c)| c).collect()
        };
        for mut child in starting {
            kill_and_reap(&mut child).await;
        }
        let mut guard = self.running.lock().await;
        if let Some(mut running) = guard.take() {
            let _ = self
                .client
                .post(format!(
                    "http://127.0.0.1:{}/internal/shutdown",
                    running.port
                ))
                .bearer_auth(&running.token.token)
                .timeout(Duration::from_secs(3))
                .send()
                .await;
            if !matches!(
                tokio::time::timeout(Duration::from_secs(3), running.child.wait()).await,
                Ok(Ok(_))
            ) {
                running
                    .child
                    .kill()
                    .await
                    .map_err(|_| unavailable("Cannot stop sidecar"))?;
            }
        }
        Ok(())
    }
    async fn stream_ws_endpoint(&self, udid: &str) -> Result<SidecarWsEndpoint, PhysicalIosError> {
        self.ws(udid, "stream.hevc").await
    }
    async fn input_ws_endpoint(&self, udid: &str) -> Result<SidecarWsEndpoint, PhysicalIosError> {
        self.ws(udid, "input").await
    }
}
