// discipline-allow: pr-oversized-diff Extracted verbatim from device/test_support.rs (zero net production growth).
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use async_trait::async_trait;
use axum::Router;
use tokio::sync::{Mutex as AsyncMutex, oneshot};
use tokio::task::JoinHandle;

use super::super::android_tools::AndroidTools;
use super::super::host::{DeviceHost, HostPhaseFn};
use super::super::local_host::LocalHostReady;
use super::super::toolchain::{DeviceHelperPaths, DeviceToolKind};
use super::super::{
    DeviceConfigureInput, DeviceError, DeviceHostDiagnostics, DeviceHostKind, DeviceHostStatus,
    DeviceHostSummary, DevicePlatform, DevicePlatformAvailability, DeviceService,
    LOCAL_DEVICE_HOST_ID, LOCAL_DEVICE_HOST_LABEL,
};
use super::{FakeAndroidTools, FakeHubDevice, FakeHubState, fake_hub_router};

/// A loopback axum server that stops (graceful shutdown, then abort) when dropped.
pub(super) struct FakeServer {
    origin: String,
    shutdown: Option<oneshot::Sender<()>>,
    task: JoinHandle<()>,
}

impl FakeServer {
    async fn bind(app: Router) -> std::io::Result<Self> {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await?;
        let addr = listener.local_addr()?;
        let (shutdown, shutdown_rx) = oneshot::channel::<()>();
        let task = tokio::spawn(async move {
            let _ = axum::serve(listener, app)
                .with_graceful_shutdown(async move {
                    let _ = shutdown_rx.await;
                })
                .await;
        });
        Ok(Self {
            origin: format!("http://{addr}"),
            shutdown: Some(shutdown),
            task,
        })
    }
}

impl Drop for FakeServer {
    fn drop(&mut self) {
        if let Some(tx) = self.shutdown.take() {
            let _ = tx.send(());
        }
        self.task.abort();
    }
}

fn fake_start_error(what: &str, err: std::io::Error) -> DeviceError {
    DeviceError::host_unavailable(
        LOCAL_DEVICE_HOST_ID,
        format!("Fake {what} could not bind a loopback port: {err}"),
    )
}

/// `DeviceHost` backed by the in-process fake hub (no Node.js, no simulator).
pub struct FakeDeviceHost {
    http: reqwest::Client,
    ios_available: bool,
    android_available: bool,
    pub(super) hub_state: Arc<FakeHubState>,
    pub(super) hub: AsyncMutex<Option<FakeServer>>,
    hub_starts: AtomicUsize,
    hub_stops: AtomicUsize,
    pub(super) hub_start_attempts: AtomicUsize,
    pub(super) hub_start_fails: AtomicBool,
    pub(super) android: FakeAndroidTools,
}

impl FakeDeviceHost {
    /// A host whose iOS platform is available and whose hub lists `devices`.
    pub fn new(devices: Vec<FakeHubDevice>) -> Arc<Self> {
        Arc::new(Self::build(devices, true))
    }

    /// A host without an available iOS platform (as on a machine without Xcode).
    pub fn without_ios() -> Arc<Self> {
        Arc::new(Self::build(Vec::new(), false))
    }

    pub fn with_android(devices: Vec<FakeHubDevice>) -> Arc<Self> {
        let mut host = Self::build(devices, true);
        host.android_available = true;
        Arc::new(host)
    }

    fn build(devices: Vec<FakeHubDevice>, ios_available: bool) -> Self {
        let hub_state = FakeHubState::new(devices);
        Self {
            android: FakeAndroidTools::new(hub_state.clone()),
            http: reqwest::Client::builder()
                .no_proxy()
                .build()
                .unwrap_or_else(|_| reqwest::Client::new()),
            ios_available,
            android_available: false,
            hub_state,
            hub: AsyncMutex::new(None),
            hub_starts: AtomicUsize::new(0),
            hub_stops: AtomicUsize::new(0),
            hub_start_attempts: AtomicUsize::new(0),
            hub_start_fails: AtomicBool::new(false),
        }
    }

    pub fn hub(&self) -> &FakeHubState {
        &self.hub_state
    }

    /// How many times the fake hub was started (a running hub is reused).
    pub fn hub_starts(&self) -> usize {
        self.hub_starts.load(Ordering::SeqCst)
    }

    /// How many times the fake hub was stopped (idle reclamation or shutdown).
    pub fn hub_stops(&self) -> usize {
        self.hub_stops.load(Ordering::SeqCst)
    }
}

#[async_trait]
impl DeviceHost for FakeDeviceHost {
    fn http(&self) -> &reqwest::Client {
        &self.http
    }

    fn diagnostics(&self) -> DeviceHostDiagnostics {
        DeviceHostDiagnostics {
            xcrun_available: self.ios_available,
            node_available: true,
            node_path: None,
            platforms: vec![
                self.platform_availability(DevicePlatform::Ios),
                self.platform_availability(DevicePlatform::Android),
            ],
            detail: None,
        }
    }

    fn platform_availability(&self, platform: DevicePlatform) -> DevicePlatformAvailability {
        let available = match platform {
            DevicePlatform::Ios => self.ios_available,
            DevicePlatform::Android => self.android_available,
        };
        DevicePlatformAvailability {
            platform,
            available,
            reason: (!available).then(|| format!("{platform} is off on the fake device host.")),
        }
    }

    async fn summary(&self) -> DeviceHostSummary {
        DeviceHostSummary {
            id: LOCAL_DEVICE_HOST_ID.to_owned(),
            kind: DeviceHostKind::Local,
            label: LOCAL_DEVICE_HOST_LABEL.to_owned(),
            platforms: vec![
                self.platform_availability(DevicePlatform::Ios),
                self.platform_availability(DevicePlatform::Android),
            ],
            tools: None,
            tool_inspection_error: None,
            hub_installed: true,
            agent_device_installed: false,
        }
    }

    async fn hub_origin(&self) -> Option<String> {
        self.hub.lock().await.as_ref().map(|s| s.origin.clone())
    }

    async fn ensure_ready(&self, on_phase: HostPhaseFn<'_>) -> Result<LocalHostReady, DeviceError> {
        let mut hub = self.hub.lock().await;
        if hub.is_none() {
            on_phase(DeviceHostStatus::Starting, None);
            self.hub_start_attempts.fetch_add(1, Ordering::SeqCst);
            if self.hub_start_fails.load(Ordering::SeqCst) {
                return Err(DeviceError::host_unavailable(
                    LOCAL_DEVICE_HOST_ID,
                    "Fake device hub refused to start.",
                ));
            }
            self.hub_state.restart_streams();
            let server = FakeServer::bind(fake_hub_router(self.hub_state.clone()))
                .await
                .map_err(|err| fake_start_error("device hub", err))?;
            self.hub_starts.fetch_add(1, Ordering::SeqCst);
            *hub = Some(server);
        }
        Ok(LocalHostReady {
            origin: hub.as_ref().map(|s| s.origin.clone()).unwrap_or_default(),
            node_path: None,
            helpers: DeviceHelperPaths::default(),
        })
    }

    async fn stop_hub(&self) {
        if self.hub.lock().await.take().is_some() {
            self.hub_state.stop_streams();
            self.hub_stops.fetch_add(1, Ordering::SeqCst);
        }
    }

    async fn shutdown(&self) {
        if self.hub.lock().await.take().is_some() {
            self.hub_state.stop_streams();
            self.hub_stops.fetch_add(1, Ordering::SeqCst);
        }
    }

    async fn install_tool(&self, _tool: DeviceToolKind) -> Result<(), DeviceError> {
        Ok(())
    }

    fn android_tools(&self) -> &dyn AndroidTools {
        &self.android
    }
}

pub fn usb_control_default_off(data_dir: &std::path::Path) {
    let dir = data_dir.join("device");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("config.json"), r#"{"usbControlDefault":false}"#).unwrap();
}

pub async fn enable_device_support(service: &DeviceService, agent_access: bool) {
    let state = service
        .configure(DeviceConfigureInput {
            enabled: Some(true),
            agent_access_enabled: Some(agent_access),
            onboarding_completed: Some(true),
            ..Default::default()
        })
        .await
        .expect("configure device support");
    assert_eq!(
        state.host_status,
        DeviceHostStatus::Ready,
        "fake device host did not become ready: {:?}",
        state.host_status_detail
    );
}

pub async fn disable_device_support(service: &DeviceService) {
    let state = service
        .configure(DeviceConfigureInput {
            enabled: Some(false),
            agent_access_enabled: Some(false),
            ..Default::default()
        })
        .await
        .expect("configure device support off");
    assert_eq!(state.host_status, DeviceHostStatus::Disabled);
}
