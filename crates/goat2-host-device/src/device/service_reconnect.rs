//! A physical Android phone that drops off USB for a moment.
//!
//! A loose cable makes a phone re-enumerate: adb gives it a new transport and lists it `offline` or not at all for one
//! to three seconds. [DeviceService::open] then finds no row for a phone GOAT listed seconds ago. It waits a short,
//! bounded time for a phone GOAT knows or adb still names. An id neither of them knows is refused at once.
use super::android_adb::AdbDeviceState;
use super::*;

/// Pauses between two looks at adb.
pub(super) const RECONNECT_STEPS: [Duration; 5] = [
    Duration::from_millis(200),
    Duration::from_millis(300),
    Duration::from_millis(500),
    Duration::from_millis(800),
    Duration::from_millis(1_000),
];

/// No look at adb starts or keeps running after this long. The listing that follows once adb has the phone back is the
/// one every open makes, with its own limits.
const RECONNECT_BUDGET: Duration = Duration::from_secs(3);

/// Kept back from the budget for the last look, so a slow adb shortens the last pause and never skips that look.
const LAST_LOOK: Duration = Duration::from_millis(400);

/// How long a phone that left the listing still counts as one that may come right back.
const RECENTLY_LEFT: Duration = Duration::from_secs(30);

/// Waits between two looks at adb; tests replace it so they never sleep.
pub type ReconnectPause = Arc<
    dyn Fn(Duration) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>
        + Send
        + Sync,
>;

/// What adb says about one serial.
enum AdbView {
    /// adb did not answer (its server may be restarting too).
    Unreadable,
    Absent,
    Listed(AdbDeviceState),
}

impl AdbView {
    /// adb itself says the phone is on its way back, or already has it.
    fn is_reconnecting(&self) -> bool {
        match self {
            Self::Listed(AdbDeviceState::Device | AdbDeviceState::Offline) => true,
            Self::Listed(AdbDeviceState::Other(state)) => {
                matches!(state.as_str(), "authorizing" | "connecting")
            }
            _ => false,
        }
    }
}

fn lists_android_phone(state: &DeviceServiceState, device_id: &str) -> bool {
    state.devices.iter().any(|d| {
        d.host_id == LOCAL_DEVICE_HOST_ID
            && d.platform == DevicePlatform::Android
            && d.physical
            && d.id.eq_ignore_ascii_case(device_id)
    })
}

/// Notes the phones a listing no longer shows, and forgets those that are back or left too long ago to matter.
pub(super) fn note_left_phones(
    noted: &mut HashMap<(String, String), Instant>,
    left: Vec<(String, String)>,
    next: &DeviceServiceState,
) {
    let now = Instant::now();
    noted.extend(left.into_iter().map(|key| (key, now)));
    noted.retain(|(host, id), left_at| {
        left_at.elapsed() < RECENTLY_LEFT
            && !next
                .devices
                .iter()
                .any(|d| d.host_id == *host && d.id == *id)
    });
}

impl DeviceService {
    /// Replaces the pause between two looks at adb.
    #[cfg(any(test, feature = "test-support"))]
    pub fn set_reconnect_pause_for_test(&self, pause: ReconnectPause) {
        *self
            .reconnect_pause
            .lock()
            .unwrap_or_else(|p| p.into_inner()) = pause;
    }

    /// Every phone that left the listing did so too long ago to be expected back.
    #[cfg(test)]
    pub(super) fn age_left_phones_for_test(&self) {
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        for left_at in guard.left_android_phones.values_mut() {
            *left_at -= RECENTLY_LEFT;
        }
    }

    /// Whether GOAT has reason to expect the physical Android phone `device_id` here: it is listed, a thread has it
    /// open, or it left the listing moments ago. Never true for an emulator, a simulator, an iPhone or an unknown id.
    pub fn expects_android_phone(&self, device_id: &str) -> bool {
        if operations::is_android_emulator_serial(device_id) {
            return false;
        }
        let guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        if !guard.config.enable_device_support || guard.shutting_down {
            return false;
        }
        let same = |host: &str, id: &str| {
            host == LOCAL_DEVICE_HOST_ID && id.eq_ignore_ascii_case(device_id)
        };
        lists_android_phone(&guard.state, device_id)
            || guard
                .state
                .sessions
                .iter()
                .any(|s| s.platform == DevicePlatform::Android && same(&s.host_id, &s.device_id))
            || guard
                .left_android_phones
                .iter()
                .any(|((host, id), left_at)| same(host, id) && left_at.elapsed() < RECENTLY_LEFT)
    }

    /// Waits for a physical Android phone the last listing did not show. True once it is listed again; false when it
    /// is unknown (at once) or did not come back in time. A phone that has not allowed USB debugging is refused with
    /// what the person has to do.
    pub async fn await_android_phone(
        &self,
        host_id: &str,
        device_id: &str,
    ) -> Result<bool, DeviceError> {
        // A companion phone is in no adb: there is nothing to look at or to wait for.
        if is_companion_phone(device_id) {
            return Ok(false);
        }
        if host_id != LOCAL_DEVICE_HOST_ID
            || operations::is_android_emulator_serial(device_id)
            || !self.is_enabled_and_active()
            || !self
                .host
                .platform_availability(DevicePlatform::Android)
                .available
            || super::android_env::adb_server_addr().is_err()
        {
            return Ok(false);
        }
        let _hub_lease = self.acquire_hub_lease().await;
        let deadline = tokio::time::Instant::now() + RECONNECT_BUDGET;
        let expected = self.expects_android_phone(device_id);
        let mut adb = self.adb_view(device_id, deadline).await;
        let mut steps = RECONNECT_STEPS.iter();
        let mut listing_error = None;
        while expected || adb.is_reconnecting() {
            let maybe_back = matches!(
                adb,
                AdbView::Unreadable | AdbView::Listed(AdbDeviceState::Device)
            );
            if maybe_back {
                // A hub that restarts meanwhile fails one listing; the next one may work.
                match self.relist_android_phone(device_id).await {
                    Ok(true) => return Ok(true),
                    Ok(false) => listing_error = None,
                    Err(err) => listing_error = Some(err),
                }
            } else {
                listing_error = None;
            }
            let Some(step) = steps.next() else { break };
            let left =
                (deadline - LAST_LOOK).saturating_duration_since(tokio::time::Instant::now());
            if left.is_zero() {
                break;
            }
            let pause = self
                .reconnect_pause
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .clone();
            pause((*step).min(left)).await;
            if tokio::time::Instant::now() >= deadline || !self.is_enabled_and_active() {
                break;
            }
            adb = self.adb_view(device_id, deadline).await;
        }
        if matches!(adb, AdbView::Listed(AdbDeviceState::Unauthorized)) {
            return Err(DeviceError::android_unauthorized(device_id));
        }
        listing_error.map_or(Ok(false), Err)
    }

    /// Lists again when a phone GOAT knows is back at the phone sidecar while GOAT's own list still misses it.
    /// Without its row the phone would bind but refuse control until the next discovery.
    pub async fn ensure_android_phone_listed(&self, device_id: &str) {
        let listed = {
            let guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            lists_android_phone(&guard.state, device_id)
        };
        if listed || !self.expects_android_phone(device_id) {
            return;
        }
        let _hub_lease = self.acquire_hub_lease().await;
        if let Err(err) = self.relist_android_phone(device_id).await {
            tracing::warn!(error = %err.message, "listing a reconnected Android phone failed");
        }
    }

    async fn adb_view(&self, device_id: &str, deadline: tokio::time::Instant) -> AdbView {
        let read = self.host.android_tools().adb_devices();
        match tokio::time::timeout_at(deadline, read).await {
            Ok(Some(entries)) => entries
                .into_iter()
                .find(|e| e.serial.eq_ignore_ascii_case(device_id))
                .map_or(AdbView::Absent, |e| AdbView::Listed(e.state)),
            _ => AdbView::Unreadable,
        }
    }

    async fn relist_android_phone(&self, device_id: &str) -> Result<bool, DeviceError> {
        let ready = self.readiness(Some(LOCAL_DEVICE_HOST_ID)).await?;
        let state = self.refresh(&ready).await?;
        Ok(lists_android_phone(&state, device_id))
    }
}
