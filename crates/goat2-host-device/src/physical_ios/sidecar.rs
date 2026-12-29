//! Lifecycle and authenticated loopback transport for the physical iOS bridge.

mod backend;
mod install;
mod normalize;
mod process;
mod transport;

pub use install::is_sidecar_venv_installed;
pub use normalize::{
    normalize_hardware_button, normalize_hid_key, normalize_hid_modifier,
    normalize_physical_input_command, normalize_stream_format,
};
pub use process::{SidecarTokenFile, parse_ready_line};

use super::*;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use process::SpawnGate;
use rand::RngCore;
use sha2::{Digest, Sha256};
#[cfg(not(windows))]
use std::path::Path;
use std::{
    collections::{HashMap, VecDeque},
    path::PathBuf,
    sync::{
        Mutex as StdMutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::{process::Command, sync::watch};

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
pub const SIDECAR_READY_MAX_BYTES: usize = 4096;
pub const SIDECAR_READY_TIMEOUT: Duration = Duration::from_secs(15);
pub const SIDECAR_PROBE_TIMEOUT: Duration = Duration::from_secs(30);
pub const SIDECAR_VENV_TIMEOUT: Duration = Duration::from_secs(60);
pub const SIDECAR_PIP_INSTALL_TIMEOUT: Duration = Duration::from_secs(300);
pub const MAX_WIFI_HOSTS: usize = 256;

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

#[derive(Clone, Debug)]
pub struct SidecarConfig {
    pub data_dir: PathBuf,
    pub install_mjpeg_fallback: bool,
    pub python_override: Option<PathBuf>,
    pub script_override: Option<PathBuf>,
    pub extra_env: Vec<(String, String)>,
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
        ready_file: Option<&std::path::Path>,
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

    fn live_touches(&self) -> std::sync::MutexGuard<'_, HashMap<(String, u8), LiveTouchOrigin>> {
        self.live_touches.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn protected_apps(&self) -> std::sync::MutexGuard<'_, goat2_contracts::PhoneProtectedApps> {
        self.protected_apps
            .lock()
            .unwrap_or_else(|p| p.into_inner())
    }

    /// The person's own list for one request; the person's own input follows none.
    fn protected_apps_for(&self, operator: bool) -> goat2_contracts::PhoneProtectedApps {
        if operator {
            return Default::default();
        }
        self.protected_apps().clone()
    }

    /// Sensitive-app blocking and protected-app lists guard agents only; the person may use any app.
    fn input_policy_fields(
        &self,
        source: InputSource,
    ) -> (bool, bool, goat2_contracts::PhoneProtectedApps) {
        let operator = source == InputSource::Operator;
        let block_sensitive = !operator && self.block_sensitive_apps.load(Ordering::Acquire);
        (operator, block_sensitive, self.protected_apps_for(operator))
    }

    #[cfg(test)]
    fn get_wifi_host(&self, udid: &str) -> Option<String> {
        self.wifi_hosts().get(udid)
    }

    fn set_wifi_host(&self, udid: String, host: String) {
        self.wifi_hosts().insert(udid, host);
    }
}
