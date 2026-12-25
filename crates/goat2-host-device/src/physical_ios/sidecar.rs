//! Lifecycle and authenticated loopback transport for the physical iOS bridge.
use super::tailnet::TAILNET_RECHECK_AFTER;
use super::*;
use async_trait::async_trait;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use rand::RngCore;
use reqwest::Method;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, VecDeque},
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    process::Stdio,
    sync::{
        Mutex as StdMutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, BufReader},
    process::{Child, Command},
    sync::watch,
};
use uuid::Uuid;

fn sidecar_command(program: impl AsRef<std::ffi::OsStr>) -> Command {
    use goat2_engine_api::spawn_guard::NoConsoleWindow;
    // A Python or uv of the person that agents can change is not used while the Vault fence is on.
    let program = goat2_engine_api::vault_fence::program::unchangeable(program.as_ref())
        .unwrap_or_else(|error| {
            goat2_host_kit::fenced_start::log_refusal("a phone tool", &error);
            "/nonexistent/changed-by-agents".into()
        });
    let mut cmd = Command::new(program);
    cmd.no_console_window();
    cmd
}

pub const PYMOBILEDEVICE3_PIN: &str = "pymobiledevice3==11.69.1";
pub const PMD_PYTCP_PIN: &str = "pmd-pytcp==0.3.9";
pub const PILLOW_PIN: &str = "pillow==11.2.1";
pub const PYAV_PIN: &str = "av==14.3.0";
pub const EMBEDDED_BRIDGE_SCRIPT: &str = include_str!("bridge_script.py");
pub const MIN_PYTHON_MINOR: u32 = 10;
pub const SIDECAR_READY_MAX_BYTES: usize = 4096;
pub const SIDECAR_READY_TIMEOUT: Duration = Duration::from_secs(15);
pub const SIDECAR_PROBE_TIMEOUT: Duration = Duration::from_secs(30);
pub const SIDECAR_VENV_TIMEOUT: Duration = Duration::from_secs(60);
pub const SIDECAR_PIP_INSTALL_TIMEOUT: Duration = Duration::from_secs(300);
pub const MAX_WIFI_HOSTS: usize = 256;

fn compact_token(raw: &str) -> String {
    raw.trim()
        .chars()
        .filter(|c| !matches!(c, ' ' | '\t' | '\n' | '\r' | '_' | '-'))
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// Normalize DOM `KeyboardEvent.key` names and common aliases to canonical bridge key tokens.
pub fn normalize_hid_key(raw: &str) -> String {
    match raw {
        " " => return "space".to_owned(),
        "\r" | "\n" => return "enter".to_owned(),
        "\t" => return "tab".to_owned(),
        _ => {}
    }
    if raw.chars().count() == 1 {
        return raw.to_owned();
    }
    let compact = compact_token(raw);
    match compact.as_str() {
        "enter" | "return" | "numpadenter" => "enter".to_owned(),
        "escape" | "esc" => "escape".to_owned(),
        "backspace" | "bs" => "backspace".to_owned(),
        "tab" => "tab".to_owned(),
        "space" | "spacebar" => "space".to_owned(),
        "up" | "arrowup" => "up".to_owned(),
        "down" | "arrowdown" => "down".to_owned(),
        "left" | "arrowleft" => "left".to_owned(),
        "right" | "arrowright" => "right".to_owned(),
        "delete" | "del" | "forwarddelete" => "delete".to_owned(),
        "insert" | "ins" => "insert".to_owned(),
        "home" => "home".to_owned(),
        "end" => "end".to_owned(),
        "pageup" | "pgup" => "pageup".to_owned(),
        "pagedown" | "pgdn" => "pagedown".to_owned(),
        "capslock" => "capslock".to_owned(),
        "volumeup" | "audiovolumeup" => "volume-up".to_owned(),
        "volumedown" | "audiovolumedown" => "volume-down".to_owned(),
        "mute" | "volumemute" | "audiovolumemute" => "mute".to_owned(),
        "lock" | "power" | "sleep" | "lockscreen" => "lock".to_owned(),
        "siri" => "siri".to_owned(),
        "f1" | "f2" | "f3" | "f4" | "f5" | "f6" | "f7" | "f8" | "f9" | "f10" | "f11" | "f12" => {
            compact
        }
        _ => raw.trim().to_owned(),
    }
}

/// Normalize DOM keyboard modifier names to canonical sidecar tokens.
pub fn normalize_hid_modifier(raw: &str) -> String {
    match compact_token(raw).as_str() {
        "shift" | "shiftleft" | "shiftright" => "shift".to_owned(),
        "ctrl" | "control" | "controlleft" | "controlright" => "ctrl".to_owned(),
        "alt" | "altleft" | "altright" | "option" | "opt" => "alt".to_owned(),
        "command" | "cmd" | "meta" | "metaleft" | "metaright" | "os" | "super" => {
            "command".to_owned()
        }
        _ => raw.trim().to_ascii_lowercase(),
    }
}

/// Normalize DOM/camelCase hardware and iOS edge-gesture button names to canonical tokens.
pub fn normalize_hardware_button(raw: &str) -> Option<&'static str> {
    normalize_physical_button_name(raw)
}

/// Canonicalize `KeyPress` and `Button` tokens before forwarding to the sidecar.
pub fn normalize_physical_input_command(command: PhysicalInputCommand) -> PhysicalInputCommand {
    match command {
        PhysicalInputCommand::KeyPress { key, modifiers } => PhysicalInputCommand::KeyPress {
            key: normalize_hid_key(&key),
            modifiers: modifiers
                .iter()
                .map(|m| normalize_hid_modifier(m))
                .collect(),
        },
        PhysicalInputCommand::Button { name } => PhysicalInputCommand::Button {
            name: normalize_hardware_button(&name)
                .map(str::to_owned)
                .unwrap_or_else(|| name.trim().to_ascii_lowercase()),
        },
        other => other,
    }
}

/// Validate and normalize the sidecar `/stream.hevc` wire format query parameter.
pub fn normalize_stream_format(raw: Option<&str>) -> Result<&'static str, PhysicalIosError> {
    match raw.map(str::trim).filter(|s| !s.is_empty()) {
        None => Ok("hvcc"),
        Some(value) if value.eq_ignore_ascii_case("hvcc") => Ok("hvcc"),
        Some(value) if value.eq_ignore_ascii_case("annexb") => Ok("annexb"),
        Some(value) if value.eq_ignore_ascii_case("mjpeg") => Ok("mjpeg"),
        Some(_) => Err(PhysicalIosError::InvalidInput(
            "Unsupported stream format".into(),
        )),
    }
}

#[derive(Debug, Clone)]
pub(crate) struct WifiEndpoint {
    pub(crate) host: String,
    /// The port of a tailnet address: discovery does not reach that far.
    pub(crate) tailnet_port: Option<u16>,
}
#[derive(Debug, Default)]
pub(crate) struct BoundedWifiHosts {
    entries: HashMap<String, WifiEndpoint>,
    order: VecDeque<String>,
}
impl BoundedWifiHosts {
    pub(crate) fn get(&self, udid: &str) -> Option<String> {
        self.endpoint(udid).map(|endpoint| endpoint.host)
    }
    pub(crate) fn endpoint(&self, udid: &str) -> Option<WifiEndpoint> {
        self.entries.get(udid).cloned()
    }
    /// Forgets a tailnet address. False when there was none.
    pub(crate) fn forget_tailnet(&mut self, udid: &str) -> bool {
        let tailnet = |known: &WifiEndpoint| validate_lan_wifi_host(&known.host).is_err();
        let known = self.entries.get(udid).is_some_and(tailnet);
        if known {
            self.entries.remove(udid);
            self.order.retain(|existing| existing != udid);
        }
        known
    }
    pub(crate) fn insert(&mut self, udid: String, host: String) {
        self.insert_endpoint(
            udid,
            WifiEndpoint {
                host,
                tailnet_port: None,
            },
        );
    }
    pub(crate) fn insert_endpoint(&mut self, udid: String, endpoint: WifiEndpoint) {
        if self.entries.contains_key(&udid) {
            self.order.retain(|existing| existing != &udid);
        } else {
            while self.entries.len() >= MAX_WIFI_HOSTS {
                if let Some(oldest) = self.order.pop_front() {
                    self.entries.remove(&oldest);
                } else {
                    self.entries.clear();
                    break;
                }
            }
        }
        self.order.push_back(udid.clone());
        self.entries.insert(udid, endpoint);
    }
    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }
}
/// Requests that only end something on the phone.
const ENDS_CONTROL: &[&str] = &["release-hid", "stop-media-stream", "close-tunnel"];
type SidecarResult<T> = Result<T, PhysicalIosError>;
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
    let (available, transport_hint, missing) = (
        std::net::TcpStream::connect_timeout(
            &([127, 0, 0, 1], 27015).into(),
            Duration::from_millis(300),
        )
        .is_ok(),
        "tcp",
        "Apple Mobile Device Support / classic iTunes Win64 (127.0.0.1:27015) is required for USB and Windows Wi-Fi usbmuxd discovery",
    );
    #[cfg(not(windows))]
    let (available, transport_hint, missing) = (
        Path::new("/var/run/usbmuxd").exists(),
        "unix",
        "usbmuxd socket /var/run/usbmuxd is unavailable",
    );
    UsbmuxdStatus {
        available,
        transport_hint,
        diagnostic: if available {
            "usbmuxd available"
        } else {
            missing
        }
        .into(),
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
        #[cfg_attr(not(unix), allow(unused_mut))]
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
struct DevicesWire {
    devices: Vec<DiscoveredDevice>,
}
#[derive(serde::Deserialize)]
struct DiscoveredDevice {
    #[serde(flatten)]
    info: PhysicalDeviceInfo,
    #[serde(default, rename = "pairingRequired")]
    pairing_required: bool,
}
#[derive(serde::Deserialize)]
struct AppsWire {
    apps: Vec<InstalledAppInfo>,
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
type SpawnedChild = (
    u64,
    Option<tokio::process::ChildStdout>,
    Option<tokio::process::ChildStderr>,
);
/// Closes process trees when dropped, so every exit of a stop (an error included) ends them.
struct CloseTrees(Vec<goat2_engine_api::spawn_guard::ProcessTree>);
impl Drop for CloseTrees {
    fn drop(&mut self) {
        for tree in &self.0 {
            tree.close();
        }
    }
}
#[derive(Default)]
struct SpawnGate {
    sealed: bool,
    next_id: u64,
    starting: HashMap<u64, Child>,
    running: Option<Running>,
    /// The process trees of the children above (Windows jobs; empty no-ops on Unix): pymobiledevice3
    /// tunnels and installers a child starts end with the sidecar on stop and shutdown, and when
    /// the host dies (#4771). Trees with nothing left running are dropped at the next spawn.
    trees: Vec<goat2_engine_api::spawn_guard::ProcessTree>,
}
struct LiveTouchOrigin {
    x: f64,
    y: f64,
    started_at: Instant,
}
pub struct SidecarBackend {
    config: SidecarConfig,
    client: reqwest::Client,
    spawn_gate: StdMutex<SpawnGate>,
    stop_epoch: AtomicU64,
    block_sensitive_apps: AtomicBool,
    protected_apps: StdMutex<goat2_contracts::PhoneProtectedApps>,
    stop_tx: watch::Sender<u64>,
    wifi_hosts: StdMutex<BoundedWifiHosts>,
    tailnet: TailnetGate,
    live_touches: StdMutex<HashMap<(String, u8), LiveTouchOrigin>>,
    #[cfg(test)]
    pre_spawn_barrier: Option<(Arc<tokio::sync::Notify>, Arc<tokio::sync::Notify>)>,
}
fn venv_python(dir: &Path) -> PathBuf {
    dir.join(if cfg!(windows) {
        "Scripts/python.exe"
    } else {
        "bin/python"
    })
}

/// Dependency-only manifest; bridge script updates do not invalidate the venv.
fn deps_manifest(install_mjpeg_fallback: bool) -> Value {
    json!({
        "pymobiledevice3": PYMOBILEDEVICE3_PIN,
        "pmd-pytcp": PMD_PYTCP_PIN,
        "pillow": PILLOW_PIN,
        "av": install_mjpeg_fallback.then_some(PYAV_PIN),
    })
}

pub fn is_sidecar_venv_installed(data_dir: &Path, install_mjpeg_fallback: bool) -> bool {
    let venv = data_dir.join("tools/physical-ios/venv");
    venv_python(&venv).is_file()
        && fs::read(venv.join("manifest.json"))
            .ok()
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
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
            spawn_gate: StdMutex::new(SpawnGate::default()),
            stop_epoch: AtomicU64::new(0),
            block_sensitive_apps: AtomicBool::new(false),
            protected_apps: StdMutex::default(),
            stop_tx: watch::channel(0).0,
            wifi_hosts: StdMutex::new(BoundedWifiHosts::default()),
            tailnet: TailnetGate::default(),
            live_touches: StdMutex::new(HashMap::new()),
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
    #[cfg(test)]
    pub(crate) fn with_tailnet(mut self, tailnet: TailnetGate) -> Self {
        self.tailnet = tailnet;
        self
    }
    #[cfg(test)]
    pub(crate) fn set_wifi_host_for_test(&self, udid: &str, host: &str) {
        self.set_wifi_host(udid.to_owned(), host.to_owned());
    }
    #[cfg(test)]
    pub(crate) fn get_wifi_host_for_test(&self, udid: &str) -> Option<String> {
        self.get_wifi_host(udid)
    }
    #[cfg(test)]
    pub(crate) fn wifi_hosts_len_for_test(&self) -> usize {
        self.wifi_hosts().len()
    }
    #[cfg(test)]
    pub(crate) fn poison_wifi_hosts_for_test(&self) {
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = self.wifi_hosts();
            panic!("intentional mutex poison for test");
        }));
    }
    #[cfg(test)]
    pub(crate) fn starting_children_len_for_test(&self) -> usize {
        self.gate().starting.len()
    }
    #[cfg(test)]
    pub(crate) async fn run_install_cmd_for_test(
        &self,
        cmd: &mut Command,
        timeout: Duration,
        ready_file: Option<&Path>,
    ) -> SidecarResult<std::process::ExitStatus> {
        let mut rx = self.stop_tx.subscribe();
        let epoch = *rx.borrow_and_update();
        self.run_cancellable_inner(cmd, epoch, &mut rx, timeout, ready_file)
            .await
    }
    fn gate(&self) -> std::sync::MutexGuard<'_, SpawnGate> {
        self.spawn_gate.lock().unwrap_or_else(|p| p.into_inner())
    }
    fn wifi_hosts(&self) -> std::sync::MutexGuard<'_, BoundedWifiHosts> {
        self.wifi_hosts.lock().unwrap_or_else(|p| p.into_inner())
    }
    /// The person's own list for one request; the person's own input follows none.
    fn protected_apps_for(&self, operator: bool) -> goat2_contracts::PhoneProtectedApps {
        if operator {
            return Default::default();
        }
        self.protected_apps
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }
    /// The address to use for a device now. One of the tailnet needs the tailnet's word again.
    async fn usable_wifi_endpoint(&self, udid: &str) -> SidecarResult<Option<WifiEndpoint>> {
        let endpoint = self.wifi_hosts().endpoint(udid);
        if let Some(endpoint) = &endpoint
            && endpoint.tailnet_port.is_some()
        {
            let host = endpoint.host.parse();
            let host = host.map_err(|_| PhysicalIosError::WifiUnavailable)?;
            if !self.tailnet.admits(host, TAILNET_RECHECK_AFTER).await {
                return Err(PhysicalIosError::WifiUnavailable);
            }
        }
        Ok(endpoint)
    }
    #[cfg(test)]
    fn get_wifi_host(&self, udid: &str) -> Option<String> {
        self.wifi_hosts().get(udid)
    }
    fn set_wifi_host(&self, udid: String, host: String) {
        self.wifi_hosts().insert(udid, host);
    }
    fn spawn_tracked(
        &self,
        cmd: &mut Command,
        epoch: u64,
        err: &str,
    ) -> SidecarResult<SpawnedChild> {
        let mut gate = self.gate();
        if gate.sealed || self.stop_epoch.load(Ordering::Acquire) != epoch {
            return Err(unavailable("Sidecar stopped during startup"));
        }
        use goat2_engine_api::spawn_guard::NoConsoleWindow;
        cmd.no_console_window();
        let (mut child, tree) = goat2_engine_api::spawn_guard::ProcessTree::spawn(cmd, |cmd| {
            goat2_engine_api::spawn_guard::spawn_locked(|| cmd.spawn())
        })
        .map_err(|_| unavailable(err))?;
        gate.trees.retain(|tree| tree.alive() != Some(false));
        gate.trees.push(tree);
        let (stdout, stderr) = (child.stdout.take(), child.stderr.take());
        let id = gate.next_id;
        gate.next_id = gate.next_id.wrapping_add(1);
        gate.starting.insert(id, child);
        Ok((id, stdout, stderr))
    }
    async fn run_cancellable(
        &self,
        cmd: &mut Command,
        epoch: u64,
        rx: &mut watch::Receiver<u64>,
        timeout: Duration,
    ) -> SidecarResult<std::process::ExitStatus> {
        self.run_cancellable_inner(cmd, epoch, rx, timeout, None)
            .await
    }
    async fn run_cancellable_inner(
        &self,
        cmd: &mut Command,
        epoch: u64,
        rx: &mut watch::Receiver<u64>,
        timeout: Duration,
        ready_file: Option<&Path>,
    ) -> SidecarResult<std::process::ExitStatus> {
        goat2_engine_api::process::scrub_host_runtime_env(cmd.as_std_mut());
        cmd.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        let (id, _, _) = self.spawn_tracked(cmd, epoch, "Sidecar installer could not start")?;
        if let Some(ready) = ready_file {
            let ready_deadline = tokio::time::Instant::now() + Duration::from_secs(10);
            while !ready.exists() {
                if tokio::time::Instant::now() >= ready_deadline {
                    self.abort_starting(id).await;
                    return Err(PhysicalIosError::Timeout);
                }
                tokio::select! {
                    biased;
                    _ = rx.changed() => {
                        self.abort_starting(id).await;
                        return Err(unavailable("Sidecar stopped during startup"));
                    }
                    _ = tokio::time::sleep(Duration::from_millis(10)) => {}
                }
            }
        }
        let deadline = tokio::time::Instant::now() + timeout;
        // Keep child in gate.starting until try_wait() confirms exit so seal_shutdown()
        // and stop_sidecar() can always kill/reap it independently of this task.
        loop {
            let poll = {
                let mut gate = self.gate();
                match gate.starting.get_mut(&id).map(Child::try_wait) {
                    Some(Ok(Some(status))) => {
                        gate.starting.remove(&id);
                        Ok(Some(status))
                    }
                    Some(Ok(None)) => Ok(None),
                    Some(Err(_)) => Err(()),
                    None => return Err(unavailable("Sidecar stopped during startup")),
                }
            };
            match poll {
                Ok(Some(status)) => return Ok(status),
                Err(()) => {
                    self.abort_starting(id).await;
                    return Err(unavailable("Sidecar installer failed"));
                }
                Ok(None) => tokio::select! {
                    biased;
                    _ = rx.changed() => {
                        self.abort_starting(id).await;
                        return Err(unavailable("Sidecar stopped during startup"));
                    }
                    _ = tokio::time::sleep_until(deadline) => {
                        self.abort_starting(id).await;
                        return Err(PhysicalIosError::Timeout);
                    }
                    _ = tokio::time::sleep(Duration::from_millis(10)) => {}
                },
            }
        }
    }
    async fn execute(
        &self,
        cmd: &mut Command,
        epoch: u64,
        rx: &mut watch::Receiver<u64>,
        timeout: Duration,
    ) -> SidecarResult<()> {
        self.run_cancellable(cmd, epoch, rx, timeout)
            .await?
            .success()
            .then_some(())
            .ok_or_else(|| unavailable("Sidecar installation failed"))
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
        rx: &mut watch::Receiver<u64>,
    ) -> SidecarResult<PathBuf> {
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
        manifest: &Value,
        rx: &mut watch::Receiver<u64>,
    ) -> SidecarResult<()> {
        if rx.has_changed().unwrap_or(true) {
            return Err(unavailable("Sidecar stopped during startup"));
        }
        let start_epoch = *rx.borrow();
        let candidates = if cfg!(windows) {
            ["python", "py"]
        } else {
            ["python3", "python"]
        };
        let mut selected = None;
        for name in candidates {
            let mut check = sidecar_command(name);
            check.args([
                "-c",
                "import sys; sys.exit(0 if sys.version_info >= (3,10) else 1)",
            ]);
            let status = self
                .run_cancellable(&mut check, start_epoch, rx, SIDECAR_PROBE_TIMEOUT)
                .await;
            if *rx.borrow() != start_epoch {
                return Err(unavailable("Sidecar stopped during startup"));
            }
            if status.is_ok_and(|s| s.success()) {
                selected = Some(name);
                break;
            }
        }
        let used_uv = if let Some(python) = selected {
            self.execute(
                sidecar_command(python).args(["-m", "venv"]).arg(stage),
                start_epoch,
                rx,
                SIDECAR_VENV_TIMEOUT,
            )
            .await?;
            false
        } else {
            let status = self
                .run_cancellable(
                    sidecar_command("uv").arg("--version"),
                    start_epoch,
                    rx,
                    SIDECAR_PROBE_TIMEOUT,
                )
                .await;
            if *rx.borrow() != start_epoch {
                return Err(unavailable("Sidecar stopped during startup"));
            }
            if !status.is_ok_and(|s| s.success()) {
                return Err(unavailable("Compatible Python 3.10+ or uv not found"));
            }
            self.execute(
                sidecar_command("uv")
                    .args(["venv", "--no-python-downloads", "--python", ">=3.10"])
                    .arg(stage),
                start_epoch,
                rx,
                SIDECAR_VENV_TIMEOUT,
            )
            .await?;
            true
        };
        let mut pip = if used_uv {
            let mut c = sidecar_command("uv");
            c.args(["pip", "install", "--python"])
                .arg(venv_python(stage));
            c
        } else {
            let mut c = sidecar_command(venv_python(stage));
            c.args(["-m", "pip", "install"]);
            c
        };
        pip.args([PYMOBILEDEVICE3_PIN, PMD_PYTCP_PIN, PILLOW_PIN]);
        if self.config.install_mjpeg_fallback {
            pip.arg(PYAV_PIN);
        }
        self.execute(&mut pip, start_epoch, rx, SIDECAR_PIP_INSTALL_TIMEOUT)
            .await?;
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
        {
            let mut gate = self.gate();
            if let Some(r) = gate.running.as_mut()
                && Self::is_live(r)?
            {
                return Ok((r.port, r.token.token.clone()));
            }
            gate.running = None;
            if gate.sealed {
                return Err(unavailable("Sidecar shut down"));
            }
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
        let mut cmd = sidecar_command(python);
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
        let (start_id, stdout, stderr) =
            self.spawn_tracked(&mut cmd, start_epoch, "Cannot start sidecar")?;
        let Some(stdout) = stdout else {
            self.abort_starting(start_id).await;
            return Err(unavailable("Cannot read sidecar readiness"));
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
        let outcome = {
            let mut gate = self.gate();
            let stopped = gate.sealed || self.stop_epoch.load(Ordering::Acquire) != start_epoch;
            match gate.starting.remove(&start_id) {
                Some(child) if !stopped => {
                    if let Some(r) = gate.running.as_mut()
                        && Self::is_live(r)?
                    {
                        Ok(((r.port, r.token.token.clone()), Some(child)))
                    } else {
                        let result = (port, token.token.clone());
                        gate.running = Some(Running { child, token, port });
                        Ok((result, None))
                    }
                }
                other => Err(other),
            }
        };
        match outcome {
            Ok((result, dup)) => {
                if let Some(mut dup) = dup {
                    kill_and_reap(&mut dup).await;
                }
                Ok(result)
            }
            Err(child) => {
                if let Some(mut child) = child {
                    kill_and_reap(&mut child).await;
                }
                Err(unavailable("Sidecar stopped during startup"))
            }
        }
    }
    async fn abort_starting(&self, id: u64) {
        if let Some(child) = self.gate().starting.get_mut(&id) {
            let _ = child.start_kill();
        }
        for _ in 0..100 {
            let done = {
                let mut gate = self.gate();
                match gate.starting.get_mut(&id).map(Child::try_wait) {
                    Some(Ok(Some(_))) => gate.starting.remove(&id).is_some(),
                    None => true,
                    _ => false,
                }
            };
            if done {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }
    async fn request(
        &self,
        method: Method,
        path: &str,
        body: Option<Value>,
    ) -> SidecarResult<reqwest::Response> {
        let mut endpoint = None;
        if let Some((udid, action)) = path
            .strip_prefix("/devices/")
            .and_then(|rest| rest.split_once('/'))
            && action != "pair-wifi"
        {
            endpoint = if ENDS_CONTROL.contains(&action) {
                // Letting go opens nothing, so it neither waits for the tailnet nor needs its word.
                self.wifi_hosts().endpoint(udid)
            } else {
                self.usable_wifi_endpoint(udid).await?
            };
        }
        let (port, token) = self.ensure_running().await?;
        let mut req = self
            .client
            .request(method, format!("http://127.0.0.1:{port}{path}"))
            .bearer_auth(token);
        if let Some(endpoint) = endpoint {
            req = req.header("x-goat-wifi-host", endpoint.host);
            if let Some(port) = endpoint.tailnet_port {
                req = req.header("x-goat-tailnet-port", port);
            }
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
            .json::<Value>()
            .await
            .ok()
            .and_then(|v| v.get("code").and_then(Value::as_str).map(str::to_owned))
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
            "pairing_required" => E::PairingRequired,
            "wifi_unavailable" => E::WifiUnavailable,
            "sidecar_unavailable" => unavailable("Sidecar unavailable"),
            "timeout" => E::Timeout,
            "device_busy" => E::DeviceBusy,
            "lock_state_unknown" => E::LockStateUnknown,
            _ => E::UpstreamError("Sidecar request failed".into()),
        })
    }
    async fn json<T: DeserializeOwned>(
        &self,
        method: Method,
        path: &str,
        body: Option<Value>,
    ) -> SidecarResult<T> {
        self.request(method, path, body)
            .await?
            .json()
            .await
            .map_err(|_| PhysicalIosError::UpstreamError("Invalid sidecar response".into()))
    }
    fn device_path(udid: &str, action: &str) -> SidecarResult<String> {
        Ok(format!("/devices/{}/{action}", validate_udid(udid)?))
    }
    fn is_live(r: &mut Running) -> SidecarResult<bool> {
        Ok(r.child
            .try_wait()
            .map_err(|_| unavailable("Cannot inspect sidecar"))?
            .is_none())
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
    ) -> SidecarResult<O> {
        let body = serde_json::to_value(options)
            .map_err(|_| PhysicalIosError::InvalidInput("Invalid options".into()))?;
        self.json(Method::POST, &Self::device_path(udid, action)?, Some(body))
            .await
    }
    async fn get_device_json<O: DeserializeOwned>(
        &self,
        udid: &str,
        action: &str,
    ) -> SidecarResult<O> {
        self.json(Method::GET, &Self::device_path(udid, action)?, None)
            .await
    }
    async fn post_device(
        &self,
        udid: &str,
        action: &str,
        body: Option<Value>,
    ) -> SidecarResult<()> {
        self.request(Method::POST, &Self::device_path(udid, action)?, body)
            .await?;
        Ok(())
    }
    async fn ws(&self, udid: &str, action: &str) -> SidecarResult<SidecarWsEndpoint> {
        self.ws_with_query(udid, action, None).await
    }
    async fn ws_with_query(
        &self,
        udid: &str,
        action: &str,
        query: Option<&str>,
    ) -> SidecarResult<SidecarWsEndpoint> {
        let canonical = validate_udid(udid)?;
        let path = Self::device_path(&canonical, action)?;
        let endpoint = self.usable_wifi_endpoint(&canonical).await?;
        let (port, bearer_token) = self.ensure_running().await?;
        let url = match query {
            Some(q) if !q.is_empty() => format!("ws://127.0.0.1:{port}{path}?{q}"),
            _ => format!("ws://127.0.0.1:{port}{path}"),
        };
        Ok(SidecarWsEndpoint {
            url,
            bearer_token,
            tailnet_port: endpoint.as_ref().and_then(|e| e.tailnet_port),
            wifi_host: endpoint.map(|e| e.host),
        })
    }
    pub async fn stream_ws_endpoint_with_format(
        &self,
        udid: &str,
        format: Option<&str>,
    ) -> SidecarResult<SidecarWsEndpoint> {
        let fmt = normalize_stream_format(format)?;
        let query = match fmt {
            "hvcc" => None,
            "annexb" => Some("format=annexb"),
            "mjpeg" => Some("format=mjpeg"),
            _ => None,
        };
        self.ws_with_query(udid, "stream.hevc", query).await
    }

    async fn discover_devices(
        &self,
        stream_for: Option<&str>,
    ) -> SidecarResult<Vec<PhysicalDeviceInfo>> {
        let devices = self
            .json::<DevicesWire>(Method::GET, "/devices", None)
            .await?
            .devices;
        // Follow the same transport preference as prefer_usb, using this response only.
        if let Some(id) = stream_for
            && devices
                .iter()
                .filter(|d| d.info.udid.eq_ignore_ascii_case(id))
                .min_by_key(|d| d.info.transport != TransportKind::Usb)
                .is_some_and(|d| d.pairing_required)
        {
            return Err(PhysicalIosError::PairingRequired);
        }
        Ok(devices.into_iter().map(|d| d.info).collect())
    }
}

#[async_trait]
impl PhysicalIosBackend for SidecarBackend {
    async fn list_devices(&self) -> SidecarResult<Vec<PhysicalDeviceInfo>> {
        self.discover_devices(None).await
    }
    async fn list_devices_for_stream(&self, udid: &str) -> SidecarResult<Vec<PhysicalDeviceInfo>> {
        self.discover_devices(Some(udid)).await
    }
    async fn foreground_state(&self, udid: &str) -> SidecarResult<ForegroundState> {
        self.get_device_json(udid, "foreground").await
    }
    async fn screenshot_png(&self, udid: &str) -> SidecarResult<Vec<u8>> {
        Ok(self
            .request(Method::GET, &Self::device_path(udid, "screenshot")?, None)
            .await?
            .bytes()
            .await
            .map_err(|_| PhysicalIosError::UpstreamError("Invalid sidecar response".into()))?
            .to_vec())
    }
    async fn observe(&self, udid: &str, options: ObserveOptions) -> SidecarResult<ObserveResult> {
        self.post_options(udid, "observe", options).await
    }
    async fn wait_stable(
        &self,
        udid: &str,
        options: WaitStableOptions,
    ) -> SidecarResult<WaitStableResult> {
        self.post_options(udid, "wait-stable", options).await
    }
    async fn wait_auth(
        &self,
        udid: &str,
        options: WaitAuthOptions,
    ) -> SidecarResult<WaitAuthResult> {
        self.post_options(udid, "wait-auth", options).await
    }
    fn pair_wifi_requests_usb_trust(&self) -> bool {
        true
    }
    async fn pair_wifi(
        &self,
        udid: &str,
        wifi_host: Option<&str>,
    ) -> SidecarResult<PairWifiResult> {
        let host = wifi_host.map(VerifiedWifiHost::lan).transpose()?;
        self.pair_verified_wifi(udid, host.as_ref(), false).await
    }
    async fn pair_verified_wifi(
        &self,
        udid: &str,
        host: Option<&VerifiedWifiHost>,
        renew_trust: bool,
    ) -> SidecarResult<PairWifiResult> {
        #[derive(serde::Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct PairWire {
            #[serde(flatten)]
            result: PairWifiResult,
            #[serde(default)]
            tailnet_port: Option<u16>,
        }
        let canonical = validate_udid(udid)?;
        let tailnet = host.is_some_and(VerifiedWifiHost::is_tailnet);
        let asked = host.map(VerifiedWifiHost::host);
        let body = json!({"wifiHost": asked, "tailnet": tailnet, "renewTrust": renew_trust});
        let path = Self::device_path(&canonical, "pair-wifi")?;
        let wire: PairWire = self.json(Method::POST, &path, Some(body)).await?;
        let PairWire {
            result,
            tailnet_port,
        } = wire;
        if tailnet {
            // Only the bridge knows that this device answered, and where.
            let answered = result.paired
                && result.udid.eq_ignore_ascii_case(&canonical)
                && result.address.as_deref() == asked;
            let (Some(host), Some(port), true) = (asked, tailnet_port, answered) else {
                return Err(PhysicalIosError::UpstreamError(
                    "The bridge did not verify this device at that address".into(),
                ));
            };
            let endpoint = WifiEndpoint {
                host: host.to_owned(),
                tailnet_port: Some(port),
            };
            self.wifi_hosts().insert_endpoint(canonical, endpoint);
        } else if result.paired
            && let Some(addr) = result.address.as_deref().or(asked)
            && validate_lan_wifi_host(addr).is_ok()
        {
            self.set_wifi_host(canonical, addr.to_owned());
        }
        Ok(result)
    }
    async fn forget_tailnet_host(&self, udid: &str) -> SidecarResult<()> {
        self.wifi_hosts().forget_tailnet(udid);
        let running = self
            .gate()
            .running
            .as_mut()
            .is_some_and(|r| Self::is_live(r).unwrap_or(false));
        if running {
            // A request without the address makes the bridge drop it and close the tunnel to it.
            self.post_device(udid, "release-hid", None).await?;
        }
        Ok(())
    }
    async fn list_apps(&self, udid: &str) -> SidecarResult<Vec<InstalledAppInfo>> {
        Ok(self.get_device_json::<AppsWire>(udid, "apps").await?.apps)
    }
    async fn springboard_icons(&self, udid: &str) -> SidecarResult<SpringBoardIconState> {
        self.get_device_json(udid, "icons").await
    }
    async fn send_input(
        &self,
        udid: &str,
        command: PhysicalInputCommand,
        control_epoch: u64,
        orientation: Orientation,
    ) -> SidecarResult<()> {
        self.send_input_for(
            udid,
            command,
            control_epoch,
            orientation,
            super::InputSource::Agent,
        )
        .await
    }
    async fn send_input_for(
        &self,
        udid: &str,
        command: PhysicalInputCommand,
        control_epoch: u64,
        orientation: Orientation,
        source: super::InputSource,
    ) -> SidecarResult<()> {
        let normalized = match normalize_physical_input_command(command) {
            PhysicalInputCommand::Button { name } if name == "app-switcher" => {
                PhysicalInputCommand::Swipe {
                    x1: 0.5,
                    y1: 0.98,
                    x2: 0.5,
                    y2: 0.55,
                    duration_ms: 400,
                }
            }
            PhysicalInputCommand::Button { name } if name == "control-center" => {
                PhysicalInputCommand::Swipe {
                    x1: 0.88,
                    y1: 0.02,
                    x2: 0.88,
                    y2: 0.35,
                    duration_ms: 220,
                }
            }
            PhysicalInputCommand::Button { name } if name == "notification-center" => {
                PhysicalInputCommand::Swipe {
                    x1: 0.35,
                    y1: 0.02,
                    x2: 0.35,
                    y2: 0.45,
                    duration_ms: 250,
                }
            }
            other => other,
        };
        let command = serde_json::to_value(normalized)
            .map_err(|_| PhysicalIosError::InvalidInput("Invalid input".into()))?;
        let operator = source == super::InputSource::Operator;
        // Sensitive-app blocking guards agents only; the person may use any app.
        let block_sensitive = !operator && self.block_sensitive_apps.load(Ordering::Acquire);
        let body = json!({"command": command, "operatorInput": operator, "controlEpoch": control_epoch, "blockSensitiveApps": block_sensitive, "protectedApps": self.protected_apps_for(operator), "orientation": orientation.hid_rotation()});
        self.post_device(udid, "input", Some(body)).await
    }
    async fn send_live_touch(
        &self,
        udid: &str,
        event: PhysicalLiveTouchEvent,
        control_epoch: u64,
        orientation: Orientation,
    ) -> SidecarResult<()> {
        self.send_live_touch_for(
            udid,
            event,
            control_epoch,
            orientation,
            super::InputSource::Agent,
        )
        .await
    }
    async fn send_live_touch_for(
        &self,
        udid: &str,
        event: PhysicalLiveTouchEvent,
        control_epoch: u64,
        orientation: Orientation,
        source: super::InputSource,
    ) -> SidecarResult<()> {
        let canonical = validate_udid(udid)?;
        match event {
            PhysicalLiveTouchEvent::TouchBegin {
                contact_id, x, y, ..
            } => {
                self.live_touches
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .insert(
                        (canonical, contact_id),
                        LiveTouchOrigin {
                            x,
                            y,
                            started_at: Instant::now(),
                        },
                    );
                Ok(())
            }
            PhysicalLiveTouchEvent::TouchMove { .. } => Ok(()),
            PhysicalLiveTouchEvent::TouchEnd {
                contact_id, x, y, ..
            } => {
                let start = self
                    .live_touches
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .remove(&(canonical, contact_id));
                let cmd = match start {
                    Some(origin) if (x - origin.x).hypot(y - origin.y) >= 0.015 => {
                        let duration_ms =
                            origin.started_at.elapsed().as_millis().clamp(60, 2_000) as u64;
                        PhysicalInputCommand::Swipe {
                            x1: origin.x,
                            y1: origin.y,
                            x2: x,
                            y2: y,
                            duration_ms,
                        }
                    }
                    _ => PhysicalInputCommand::Tap { x, y },
                };
                self.send_input_for(udid, cmd, control_epoch, orientation, source)
                    .await
            }
            PhysicalLiveTouchEvent::TouchCancel { contact_id } => {
                self.live_touches
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .remove(&(canonical, contact_id));
                self.release_hid(udid).await
            }
        }
    }
    async fn launch_app(
        &self,
        udid: &str,
        bundle_id: &str,
        control_epoch: u64,
    ) -> SidecarResult<()> {
        self.launch_app_for(udid, bundle_id, control_epoch, super::InputSource::Agent)
            .await
    }
    async fn launch_app_for(
        &self,
        udid: &str,
        bundle_id: &str,
        control_epoch: u64,
        source: super::InputSource,
    ) -> SidecarResult<()> {
        let operator = source == super::InputSource::Operator;
        let block_sensitive = !operator && self.block_sensitive_apps.load(Ordering::Acquire);
        let body = json!({"bundleId": validate_bundle_id(bundle_id)?, "controlEpoch": control_epoch, "blockSensitiveApps": block_sensitive, "protectedApps": self.protected_apps_for(operator), "operatorInput": operator});
        self.post_device(udid, "launch", Some(body)).await
    }
    async fn revoke_control(&self, udid: &str, epoch: u64) -> Result<(), PhysicalIosError> {
        let running_info = {
            let mut gate = self.gate();
            gate.running.as_mut().and_then(|r| {
                Self::is_live(r)
                    .ok()
                    .filter(|&ok| ok)
                    .map(|_| (r.port, r.token.token.clone()))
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
            .json(&json!({"controlEpoch": epoch}))
            .timeout(Duration::from_secs(2))
            .send()
            .await
            .is_ok_and(|resp| resp.status().is_success());
        if !ack {
            let _ = self.stop_sidecar().await;
            return Err(unavailable(
                "Sidecar failed to acknowledge revocation and was fenced",
            ));
        }
        Ok(())
    }
    async fn ax_elements(&self, udid: &str) -> SidecarResult<Value> {
        self.get_device_json(udid, "ax").await
    }
    async fn release_hid(&self, udid: &str) -> SidecarResult<()> {
        self.post_device(udid, "release-hid", None).await
    }
    async fn stop_media_stream(&self, udid: &str, stop_all: bool) -> SidecarResult<()> {
        self.post_device(
            udid,
            "stop-media-stream",
            Some(json!({"stopAll": stop_all})),
        )
        .await
    }
    async fn close_tunnel(&self, udid: &str) -> SidecarResult<()> {
        self.post_device(udid, "close-tunnel", None).await
    }
    fn set_protected_apps(&self, apps: goat2_contracts::PhoneProtectedApps) {
        *self
            .protected_apps
            .lock()
            .unwrap_or_else(|p| p.into_inner()) = apps;
    }
    fn set_block_sensitive_apps(&self, enabled: bool) {
        self.block_sensitive_apps.store(enabled, Ordering::Release);
    }
    fn seal_shutdown(&self) {
        let mut gate = self.gate();
        gate.sealed = true;
        self.bump_stop_epoch();
        for child in gate.starting.values_mut() {
            let _ = child.start_kill();
        }
        for tree in gate.trees.drain(..) {
            tree.close();
        }
    }
    async fn stop_sidecar(&self) -> SidecarResult<()> {
        let (starting, running, trees) = {
            let mut gate = self.gate();
            self.bump_stop_epoch();
            (
                gate.starting.drain().map(|(_, c)| c).collect::<Vec<_>>(),
                gate.running.take(),
                std::mem::take(&mut gate.trees),
            )
        };
        // Whatever the stop below does, everything the sidecar's children started ends with it.
        let _close_trees = CloseTrees(trees);
        for mut child in starting {
            kill_and_reap(&mut child).await;
        }
        if let Some(mut running) = running {
            let url = format!("http://127.0.0.1:{}/internal/shutdown", running.port);
            let _ = self
                .client
                .post(url)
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
    async fn stream_ws_endpoint(&self, udid: &str) -> SidecarResult<SidecarWsEndpoint> {
        self.ws(udid, "stream.hevc").await
    }
    async fn stream_ws_endpoint_for_format(
        &self,
        udid: &str,
        format: &'static str,
    ) -> SidecarResult<SidecarWsEndpoint> {
        self.stream_ws_endpoint_with_format(udid, Some(format))
            .await
    }
    async fn input_ws_endpoint(&self, udid: &str) -> SidecarResult<SidecarWsEndpoint> {
        self.ws(udid, "input").await
    }
    async fn set_keep_awake(&self, udid: &str, enabled: bool) -> SidecarResult<bool> {
        #[derive(serde::Deserialize)]
        struct KeepAwakeWire {
            active: bool,
        }
        let path = Self::device_path(udid, "keep-awake")?;
        if !enabled {
            // Releasing must never cold-start a stopped sidecar: a stopped sidecar already
            // dropped its RSD connections, and with them every power assertion it held.
            let running = {
                let mut gate = self.gate();
                gate.running
                    .as_mut()
                    .is_some_and(|r| Self::is_live(r).unwrap_or(false))
            };
            if !running {
                return Ok(false);
            }
        }
        let wire: KeepAwakeWire = self
            .json(Method::POST, &path, Some(json!({"enabled": enabled})))
            .await?;
        Ok(wire.active)
    }
}
