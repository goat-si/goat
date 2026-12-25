//! Device session release, physical iOS recovery hints, `screen.phone()` quick-start guidance,
//! and safe cleanup of retired external CLI artifacts.

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex as StdMutex};

use sha2::{Digest as _, Sha256};
use tokio::sync::Mutex as AsyncMutex;

use super::{DeviceError, DevicePlatform, DeviceSession, DeviceSummary};

fn sha256_prefix_24(input: &str) -> String {
    let digest = Sha256::digest(input.as_bytes());
    let mut hex = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(hex, "{byte:02x}");
    }
    hex[..24].to_owned()
}

/// Deterministic session id: `goat2-<sha256(threadId + "\0" + hostId + "\0" + deviceId)[..24]>`.
pub fn agent_device_session(thread_id: &str, host_id: &str, device_id: &str) -> String {
    let key = format!("{thread_id}\0{host_id}\0{device_id}");
    format!("goat2-{}", sha256_prefix_24(&key))
}

/// The id earlier builds gave the same session. It still names credential files they left on disk.
pub(super) fn legacy_agent_device_session(
    thread_id: &str,
    host_id: &str,
    device_id: &str,
) -> String {
    let key = format!("{thread_id}\0{host_id}\0{device_id}");
    format!("t3-{}", sha256_prefix_24(&key))
}

fn is_real_dir(path: &Path) -> bool {
    std::fs::symlink_metadata(path)
        .is_ok_and(|meta| !meta.file_type().is_symlink() && meta.file_type().is_dir())
}

/// Safely remove stale launcher shims and per-host endpoint configs left behind by retired
/// external CLI builds, without following symlinks or touching unrelated files.
pub fn cleanup_legacy_agent_device_artifacts(data_dir: &Path) {
    let device_dir = data_dir.join("device");
    if !is_real_dir(&device_dir) {
        return;
    }

    let bin_dir = device_dir.join("bin");
    if is_real_dir(&bin_dir) {
        for file in [
            "agent-device",
            "agent-device.cmd",
            "agent-device-launcher.mjs",
        ] {
            let candidate = bin_dir.join(file);
            if std::fs::symlink_metadata(&candidate).is_ok_and(|meta| meta.file_type().is_file()) {
                let _ = std::fs::remove_file(candidate);
            }
        }
        let _ = std::fs::remove_dir(&bin_dir);
    }

    let hosts_dir = device_dir.join("hosts");
    if is_real_dir(&hosts_dir)
        && let Ok(entries) = std::fs::read_dir(&hosts_dir)
    {
        for entry in entries.flatten() {
            if entry.file_type().is_ok_and(|ft| ft.is_file())
                && entry
                    .file_name()
                    .to_str()
                    .is_some_and(|n| n.ends_with(".json") || n.ends_with(".tmp"))
            {
                let _ = std::fs::remove_file(entry.path());
            }
        }
        let _ = std::fs::remove_dir(&hosts_dir);
    }
}

/// One-line next step for a physical iOS Phone Use error code, appended to agent-facing
/// errors so an agent recovers (or stops and asks) instead of retrying blindly.
pub fn physical_ios_recovery_hint(code: &str) -> Option<&'static str> {
    Some(match code {
        "sensor_conflict_9022" => {
            "Another live view holds the iOS device's media sensor (CoreDevice 9022): call stop-all-streams for this device, then retry once."
        }
        "device_locked" => {
            "The iOS device is locked: ask the person to unlock it, call wait-auth, then observe again before acting."
        }
        "lock_state_unknown" => {
            "The iOS device's lock state could not be confirmed: retry in a moment; ask the person to unlock only when device_locked is reported."
        }
        "foreground_unknown" => {
            "The person protects some apps from agents, and this host can not check the screen for them: do not retry; ask the person to take the action, or to change the protected apps in the device settings of this host."
        }
        "device_busy" => "Another capture of this iOS device is in progress: retry shortly.",
        "privacy_curtain_active" => {
            "The privacy curtain is holding the iOS device's screen back (a secret fill or a pause in progress, or no confirmed observation yet): call observe, then retry; if observe fails, its error names the cause; if the person paused the device, wait until they resume it."
        }
        "developer_mode_disabled" => {
            "Enable Developer Mode on the iOS device: Settings -> Privacy & Security -> Developer Mode, restart the device and confirm, then retry."
        }
        "stale_screen" => {
            "The screen changed since your observation: call observe again and act on the new observation id."
        }
        "control_disabled" => {
            "Control is off for this iOS device (read-only): stop device actions and ask the person to allow control in the Device panel."
        }
        "device_paused" => {
            "The person paused this device: stop device actions and wait until they resume it from the Device panel."
        }
        "launch_rejected" => {
            "The requested app could not be launched on this device: verify the bundle or package identifier is installed and launchable."
        }
        "background_hid_unavailable" => {
            "Headless background HID is unavailable for this iOS Simulator (CoreDevice UniversalHID failed closed without stealing macOS focus): verify simulator/Xcode CoreDevice readiness or restart the simulator, then retry observe."
        }
        "partial_touch_injection_refused" => {
            "A touch gesture failed partway through after initial contact (best-effort ACTION_CANCEL sent; effect unknown): observe to verify screen state (and call releaseHid if needed) before acting again."
        }
        "client_disconnected" => {
            "The sidecar or device client disconnected before finishing the request: check device.list / screen.discover() and observe again before retrying."
        }
        "secret_handle_required" => {
            "A secret handle is required for this secure operation: request a credential with goat_handoff_create and pass it to phone.fillSecret()."
        }
        _ => return None,
    })
}

/// Format quick-start instructions for driving an opened device through `screen.phone()`
/// inside `goat_screen_run` (powered by `agent-iphone`).
pub fn device_quick_start(device: &DeviceSummary) -> String {
    let device_id_json =
        serde_json::to_string(&device.id).unwrap_or_else(|_| format!("{:?}", device.id));
    let platform_notes = match (device.platform, device.physical) {
        (DevicePlatform::Ios, false) => {
            "iOS Simulator: Driven headlessly in the background via screen.phone() in goat_screen_run (powered by agent-iphone) without foregrounding Simulator.app or DeviceHub.app (Xcode 27+); if headless HID is unavailable it fails closed with background_hid_unavailable instead of stealing macOS focus. Use xcrun simctl only as a fallback for capabilities screen.phone() does not cover (such as installing .app bundles or opening custom simulator settings)."
        }
        (DevicePlatform::Ios, true) => {
            "Physical iOS/iPadOS: Driven over GOAT's CoreDevice Phone Use bridge and screen.phone() in goat_screen_run. Errors carry hints: sensor_conflict_9022 -> stop-all-streams then retry once; device_locked -> ask the person to unlock, then wait-auth; stale_screen -> observe again; control_disabled or device_paused -> stop and ask the person (only they can re-enable)."
        }
        (DevicePlatform::Android, true) => {
            "Physical Android (USB or Wi-Fi ADB): Driven via screen.phone() in goat_screen_run (powered by agent-iphone). Use adb only as a fallback for capabilities screen.phone() does not cover (such as installing APKs or inspecting logs)."
        }
        (DevicePlatform::Android, false) => {
            "Android Emulator: Driven via screen.phone() in goat_screen_run (powered by agent-iphone). Use adb only as a fallback for capabilities screen.phone() does not cover (such as installing APKs or inspecting logs)."
        }
    };
    let ime_and_platform_guidance = if device.platform == DevicePlatform::Android {
        "For Korean, CJK, Unicode, or emoji on Android, prefer phone.type(obs.ref(N), text) inside goat_screen_run and verify the committed text via phone.observe({ screenshot: true }) before submitting (raw `adb shell input text` is ASCII-only). If using adb as a fallback, never run `adb kill-server` or `adb reboot`, never shut down physical devices or user-launched emulators, and connect wireless ADB using the IP:CONNECT_PORT shown on the main Wireless debugging screen (never the ephemeral pairing port)."
    } else if device.physical {
        "For Korean, CJK, Unicode, or emoji on physical iOS, phone.type(obs.ref(N), text) uses IME-safe pasteboard entry; verify the committed state via phone.observe({ screenshot: true }) or goat_device_screenshot before tapping Submit, and confirm/commit any active IME candidate bar first."
    } else {
        "For Korean, CJK, Unicode, or emoji on iOS Simulator, use phone.type(obs.ref(N), text) inside goat_screen_run and verify the committed text via phone.observe({ screenshot: true }) or goat_device_screenshot before tapping Submit; if an IME composition candidate bar is active, confirm/commit before tapping Submit."
    };
    [
        format!(
            "The user is watching {} ({}) in the Device panel.",
            device.name, device.version
        ),
        "Drive this device with screen.phone() inside goat_screen_run (powered by agent-iphone). Call goat_describe {path:'screen.run', detail:'full', topic:'phone'} or read the phone-use skill for full recipes and refusal codes.".to_owned(),
        "Typical goat_screen_run cell:".to_owned(),
        format!("  const phone = await screen.phone({device_id_json});"),
        "  await phone.claimControl();                           // 0 args; required before mutating input".to_owned(),
        "  const obs = await phone.observe({ screenshot: true }); // @eN refs + screenshot".to_owned(),
        "  await phone.tap(obs.ref(3));".to_owned(),
        "  await phone.type(obs.ref(5), \"text\");                 // target FIRST, text SECOND".to_owned(),
        "  await phone.openApp(\"<bundle-or-package-id>\");".to_owned(),
        "  await phone.press(\"home\");".to_owned(),
        "  await phone.releaseControl();                         // 0 args when done".to_owned(),
        "Prefer @eN refs from phone.observe() over raw coordinates. Use goat_device_screenshot for standalone PNG captures. simctl, adb, and xcrun remain available only as fallbacks for anything screen.phone() does not cover.".to_owned(),
        "For remote hosts, arrange builds, app installation, and any Metro reverse forwarding yourself. GOAT provides discovery, streaming, and control only.".to_owned(),
        "Tier 1 (Default — Hands-Free Execution): Assume the user cannot touch their keyboard, mouse, phone, or iPad. Never punt taps, gestures, typing, navigation, or verification to the user; exhaust permitted tools to execute and visually verify end-to-end. Sensitive-app blocking is opt-in (Settings -> Devices -> Block sensitive apps, off by default): once a person turns it on, while a password manager, authenticator, Wallet or system authentication sheet is in front, screen.phone() refuses input and reads with hard_denied_app; hand that step to the person. The same switch blocks banking/wallet launches on physical iOS devices (blocked_bundle).".to_owned(),
        "Tier 2 (Approval-Gated Actions): For payments, external sends/posts, or irreversible deletes, ask only for a lightweight Yes/No approval using decision.request; once approved, execute every tap and step yourself.".to_owned(),
        "Tier 3 (Hard OS/Platform Human Boundaries ONLY): Pause with a minimal one-step prompt only for Face ID, Touch ID, device passcode, or CAPTCHA; never bypass these boundaries, and resume automatically once cleared.".to_owned(),
        ime_and_platform_guidance.to_owned(),
        platform_notes.to_owned(),
    ]
    .into_iter()
    .filter(|line| !line.is_empty())
    .collect::<Vec<_>>()
    .join("\n")
}

/// One device session GOAT tracked for a thread's device.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct AgentSessionTarget {
    pub thread_id: String,
    pub host_id: String,
    pub device_id: String,
}

impl AgentSessionTarget {
    pub fn new(
        thread_id: impl Into<String>,
        host_id: impl Into<String>,
        device_id: impl Into<String>,
    ) -> Self {
        Self {
            thread_id: thread_id.into(),
            host_id: host_id.into(),
            device_id: device_id.into(),
        }
    }
}

/// Result of releasing one tracked device session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentCloseResult {
    Closed,
    Absent,
    Pending,
}

struct PendingDrop {
    target: AgentSessionTarget,
    drop_gen: u64,
}

#[derive(Default)]
struct ReleaserState {
    drops: u64,
    pending: HashMap<AgentSessionTarget, PendingDrop>,
    admissions: HashMap<AgentSessionTarget, Arc<AsyncMutex<()>>>,
    target_configs: HashMap<AgentSessionTarget, PathBuf>,
}

/// Tracks dropped device sessions and serializes open/close per `(threadId, hostId, deviceId)`.
#[derive(Clone, Default)]
pub struct AgentSessionReleaser {
    state: Arc<StdMutex<ReleaserState>>,
}

impl AgentSessionReleaser {
    pub fn new() -> Self {
        Self::default()
    }

    fn admission_lock(&self, target: &AgentSessionTarget) -> Arc<AsyncMutex<()>> {
        let mut guard = self
            .state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        guard
            .admissions
            .entry(target.clone())
            .or_insert_with(|| Arc::new(AsyncMutex::new(())))
            .clone()
    }

    /// Run `fut` exclusively for `target` so closing never overlaps reopening the same session.
    pub async fn exclusive<F, Fut, T>(&self, target: &AgentSessionTarget, fut: F) -> T
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = T>,
    {
        let lock = self.admission_lock(target);
        let _permit = lock.lock().await;
        fut().await
    }

    /// Record any sessions present in `previous` that are absent from `next`.
    pub fn track(&self, previous: &[DeviceSession], next: &[DeviceSession]) {
        let kept: HashSet<AgentSessionTarget> = next
            .iter()
            .map(|s| AgentSessionTarget::new(&s.thread_id, &s.host_id, &s.device_id))
            .collect();
        let mut guard = self
            .state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        for session in previous {
            let target =
                AgentSessionTarget::new(&session.thread_id, &session.host_id, &session.device_id);
            if !kept.contains(&target) {
                guard.drops += 1;
                let drop_gen = guard.drops;
                guard
                    .pending
                    .insert(target.clone(), PendingDrop { target, drop_gen });
            }
        }
    }

    /// Remember the exact config path issued for `target` so release cleans it up.
    pub fn record_target_config(&self, target: &AgentSessionTarget, config_path: PathBuf) {
        let mut guard = self
            .state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        guard.target_configs.insert(target.clone(), config_path);
    }

    /// Return the config path previously issued for `target`, if any.
    pub fn target_config(&self, target: &AgentSessionTarget) -> Option<PathBuf> {
        self.state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .target_configs
            .get(target)
            .cloned()
    }

    /// Whether any dropped device session is still waiting for cleanup to finish.
    pub fn has_pending(&self) -> bool {
        !self
            .state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .pending
            .is_empty()
    }

    pub fn has_pending_for(&self, device_id: &str) -> bool {
        self.state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .pending
            .keys()
            .any(|target| target.device_id == device_id)
    }

    fn retire(&self, target: &AgentSessionTarget, drop_gen: u64) {
        let mut guard = self
            .state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        if guard
            .pending
            .get(target)
            .is_some_and(|entry| entry.drop_gen == drop_gen)
        {
            guard.pending.remove(target);
            guard.target_configs.remove(target);
        }
    }

    /// Number of sessions currently queued for release.
    pub fn pending_count(&self) -> usize {
        self.state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .pending
            .len()
    }

    /// Flush all pending closes for `thread_id`; failures stay queued for the next close/release.
    pub async fn flush<GetOpen, GetOpenFut, CloseFn, CloseFut>(
        &self,
        thread_id: &str,
        get_open: GetOpen,
        close_fn: CloseFn,
    ) -> Result<(), DeviceError>
    where
        GetOpen: Fn() -> GetOpenFut,
        GetOpenFut: Future<Output = Vec<DeviceSession>>,
        CloseFn: Fn(AgentSessionTarget) -> CloseFut,
        CloseFut: Future<Output = Result<AgentCloseResult, DeviceError>>,
    {
        let entries: Vec<(AgentSessionTarget, u64)> = {
            let guard = self
                .state
                .lock()
                .unwrap_or_else(|poison| poison.into_inner());
            guard
                .pending
                .values()
                .filter(|entry| entry.target.thread_id == thread_id)
                .map(|entry| (entry.target.clone(), entry.drop_gen))
                .collect()
        };

        let mut first_error: Option<DeviceError> = None;
        for (target, drop_gen) in entries {
            let lock = self.admission_lock(&target);
            let _permit = lock.lock().await;
            let open = get_open().await;
            let reopened = open.iter().any(|s| {
                s.thread_id == target.thread_id
                    && s.host_id == target.host_id
                    && s.device_id == target.device_id
            });
            if reopened {
                self.retire(&target, drop_gen);
                continue;
            }
            match close_fn(target.clone()).await {
                Ok(AgentCloseResult::Closed | AgentCloseResult::Absent) => {
                    self.retire(&target, drop_gen);
                }
                Ok(AgentCloseResult::Pending) => {}
                Err(err) => {
                    if first_error.is_none() {
                        first_error = Some(err);
                    }
                }
            }
        }

        match first_error {
            Some(err) => Err(err),
            None => Ok(()),
        }
    }
}

#[cfg(test)]
#[path = "agent_tests.rs"]
mod tests;
