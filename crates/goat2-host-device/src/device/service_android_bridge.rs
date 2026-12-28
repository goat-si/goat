//! Android companion phones in `DeviceService`: connecting, the device row, a person's control choice,
//! pause and revoke, and the phone's notifications. No USB and no adb.

use goat2_phone::{
    CompanionDriverRegistrar, DeviceDescriptor, DisconnectCause, Orientation, PhoneGuardToggles,
    Platform,
};

use super::android_bridge_client::{BridgeError, FenceLevel, FenceMark, FrameSink, FrameStream};
use super::android_bridge_driver::AndroidBridgeDriver;
use super::android_bridge_pairing::{
    AcceptedAndroidBridge, AndroidBridgeInvite, AndroidBridgePeer, PairingStore, UpgradeProof,
    is_android_bridge_id,
};
use super::android_bridge_protocol::{
    BridgeNotification, HealthResult, MissingServices, ReplyStatus,
};
use super::android_bridge_replies::ReplyLedger;
use super::android_bridge_session::{AndroidBridgeSession, AndroidNotificationReply};
use super::*;

/// The transport tag of a companion phone's device row.
pub const ANDROID_BRIDGE_TRANSPORT: &str = "android_bridge";
/// How often a quiet phone is asked whether it is still there.
const HEARTBEAT: Duration = Duration::from_secs(20);
const MAX_NAME_CHARS: usize = 80;

pub(super) struct AndroidBridges {
    pairings: PairingStore,
    sessions: StdMutex<HashMap<String, Arc<AndroidBridgeSession>>>,
    registrar: StdRwLock<Option<Arc<dyn CompanionDriverRegistrar>>>,
    toggles: Arc<PhoneGuardToggles>,
    /// The service these phones belong to, for work that outlives the call that asked for it.
    service: std::sync::OnceLock<std::sync::Weak<DeviceService>>,
    /// Why each phone that was here is away.
    away: StdMutex<HashMap<String, DisconnectCause>>,
    /// The replies each phone was sent, kept while it is away.
    replies: StdMutex<HashMap<String, ReplyLedger>>,
    /// One phone connects, is replaced, leaves, is unpaired or gets another control choice at a time.
    /// A connection reads its pairing and publishes itself under this lock, so it can not go ahead
    /// with a pairing or a choice that a person took back meanwhile.
    change: AsyncMutex<()>,
}

impl AndroidBridges {
    pub(super) fn new(data_dir: &Path) -> Self {
        Self {
            pairings: PairingStore::load(data_dir),
            sessions: StdMutex::new(HashMap::new()),
            registrar: StdRwLock::new(None),
            toggles: Arc::default(),
            service: std::sync::OnceLock::new(),
            away: StdMutex::new(HashMap::new()),
            replies: StdMutex::new(HashMap::new()),
            change: AsyncMutex::new(()),
        }
    }

    pub(super) fn set_service(&self, service: &Arc<DeviceService>) {
        let _ = self.service.set(Arc::downgrade(service));
    }

    fn service(&self) -> Option<Arc<DeviceService>> {
        self.service.get()?.upgrade()
    }

    pub(super) fn toggles(&self) -> Arc<PhoneGuardToggles> {
        self.toggles.clone()
    }

    fn sessions(&self) -> std::sync::MutexGuard<'_, HashMap<String, Arc<AndroidBridgeSession>>> {
        self.sessions.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn session(&self, device_id: &str) -> Option<Arc<AndroidBridgeSession>> {
        self.sessions().get(device_id).cloned()
    }

    fn away(&self) -> std::sync::MutexGuard<'_, HashMap<String, DisconnectCause>> {
        self.away.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn replies(&self) -> std::sync::MutexGuard<'_, HashMap<String, ReplyLedger>> {
        self.replies.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn registrar(&self) -> Option<Arc<dyn CompanionDriverRegistrar>> {
        self.registrar
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }
}

/// Ends the connection when the task that serves it goes away.
struct CloseOnDrop(Arc<AndroidBridgeSession>);

impl Drop for CloseOnDrop {
    fn drop(&mut self) {
        self.0.close(DisconnectCause::ClosedByHost);
    }
}

struct AbortTask(AbortHandle);

impl Drop for AbortTask {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// A person's resume of a companion phone, bound to the connection and to the pauses it had when the
/// person asked. Whatever pauses or stops the phone later wins.
pub(super) struct BridgeResume {
    device_id: String,
    session: Arc<AndroidBridgeSession>,
    pauses: u64,
    /// False when the phone engine did not have this connection yet. A stop made in the engine then
    /// went past it, so this resume must not finish.
    registered: bool,
}

impl BridgeResume {
    fn begin(device_id: &str, session: Arc<AndroidBridgeSession>) -> Self {
        Self {
            device_id: device_id.to_owned(),
            registered: session.is_registered(),
            pauses: session.pauses(),
            session,
        }
    }
}

fn paused_on_phone() -> DeviceError {
    DeviceError::operation_failed(
        "resume device",
        "paused_on_phone",
        "The pause was made on the phone. Resume it in the companion app first.",
        false,
    )
}

/// The phone, or the service on it that a call needs, is away.
fn away_error(cause: DisconnectCause) -> DeviceError {
    let message = format!("{} {}", cause.message(), cause.next_step());
    DeviceError::operation_failed("companion phone", cause.subcode(), message, true)
}

fn bridge_error(err: &BridgeError) -> DeviceError {
    if let (Some(cause), false) = (err.cause, err.maybe_sent) {
        return away_error(cause);
    }
    let message = if err.maybe_sent {
        "The companion phone may have done this, but its answer did not arrive. Look at the phone before trying again."
    } else {
        "The companion phone did not do this."
    };
    DeviceError::operation_failed("companion phone", err.code.clone(), message, err.retryable)
}

fn plain_name(raw: &str, fallback: &str) -> String {
    let name: String = raw
        .chars()
        .filter(|c| !c.is_control())
        .take(MAX_NAME_CHARS)
        .collect();
    let name = name.trim();
    if name.is_empty() { fallback } else { name }.to_owned()
}

fn row_of(device_id: &str, health: &HealthResult) -> DeviceSummary {
    DeviceSummary {
        host_id: LOCAL_DEVICE_HOST_ID.to_owned(),
        id: device_id.to_owned(),
        platform: DevicePlatform::Android,
        name: plain_name(&health.model, "Android phone"),
        version: plain_name(&health.os_version, "unknown"),
        booted: true,
        physical: true,
        transport: Some(ANDROID_BRIDGE_TRANSPORT.to_owned()),
        paused: None,
        allow_control: Some(false),
        locked: health.locked,
        wait_auth: None,
    }
}

/// Puts the connected companion phones back into a state built from an adb or hub listing, which
/// never names them.
pub(super) fn overlay_android_bridges(next: &mut DeviceServiceState, rows: &[DeviceSummary]) {
    next.devices.retain(|d| !is_android_bridge_id(&d.id));
    if next.host_status != DeviceHostStatus::Disabled {
        next.devices.extend(rows.iter().cloned());
    }
}

impl DeviceService {
    /// A code that lets one Android companion app connect to this host. `endpoint` is the address
    /// the app dials (`wss://`, or `ws://` to 127.0.0.1); without one, this host's local server.
    pub fn pair_android_bridge(
        &self,
        endpoint: Option<&str>,
    ) -> Result<AndroidBridgeInvite, DeviceError> {
        self.require_bridge_support()?;
        let local = self.local_host_base_url();
        let endpoint = match (endpoint, &local) {
            (Some(endpoint), _) => endpoint.to_owned(),
            (None, Some(base)) => base.replacen("http", "ws", 1),
            (None, None) => {
                return Err(DeviceError::invalid_input(
                    "Name the address the companion app should dial.",
                ));
            }
        };
        self.android_bridges.pairings.issue(&endpoint)
    }

    fn require_bridge_support(&self) -> Result<(), DeviceError> {
        if self.is_enabled_and_active() {
            return Ok(());
        }
        Err(DeviceError::permission_denied(
            "device_support_disabled",
            "Device support is off on this machine.",
        ))
    }

    /// Checks a connection request of a companion app. `None` refuses it.
    pub fn accept_android_bridge(
        &self,
        proof: UpgradeProof<'_>,
        peer: &AndroidBridgePeer,
    ) -> Option<AcceptedAndroidBridge> {
        self.require_bridge_support().ok()?;
        self.android_bridges.pairings.accept(proof, peer)
    }

    /// Serves an accepted connection until it ends, the phone revokes it, or `cancelled` completes.
    pub async fn serve_android_bridge(
        self: &Arc<Self>,
        accepted: AcceptedAndroidBridge,
        (sink, stream): (FrameSink, FrameStream),
        cancelled: impl std::future::Future<Output = ()> + Send,
    ) {
        let id = accepted.device_id;
        let replies = self
            .android_bridges
            .replies()
            .entry(id.clone())
            .or_default()
            .clone();
        let session = Arc::new(AndroidBridgeSession::start(
            sink,
            stream,
            self.android_bridges.toggles(),
            replies,
        ));
        let _close = CloseOnDrop(session.clone());
        tokio::pin!(cancelled);
        let connected = tokio::select! {
            done = self.connect_android_bridge(&id, &session) => done,
            () = &mut cancelled => false,
        };
        if connected {
            let _heartbeat = AbortTask(tokio::spawn(heartbeat(session.clone())).abort_handle());
            tokio::select! {
                () = self.follow_android_bridge(&id, &session) => {}
                () = &mut cancelled => {}
            }
        }
        session.close(DisconnectCause::ClosedByHost);
        // Whatever ended the connection, what the phone said before it still holds.
        if session.is_revoked() {
            self.forget_android_bridge(&id).await;
        } else if session.is_paused() {
            self.record_phone_pause(&id, &session).await;
        }
        self.disconnect_android_bridge(&id, &session).await;
    }

    /// Tells the rest of the host about a pause the session already has, also before the phone was
    /// ever listed. It is no new pause, so the session's count stays.
    async fn record_phone_pause(&self, id: &str, session: &AndroidBridgeSession) {
        if self.android_bridges.pairings.control(id).is_none() {
            return;
        }
        {
            let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            // Resumed again meanwhile: a resume lifts the pause under this lock. With device support
            // off everything is stopped, and that ends when a person turns it on.
            if !session.is_paused() || !guard.config.enable_device_support {
                return;
            }
            guard
                .paused_devices
                .insert((LOCAL_DEVICE_HOST_ID.to_owned(), id.to_owned()));
        }
        // Not listed yet: connecting applies the recorded pause.
        if let Err(err) = self.pause_known_device(None, id, false).await {
            tracing::info!(device = %id, reason = %err.reason, "companion phone paused before it was listed");
        }
    }

    /// Pauses the phone in the engine when a pause is recorded, after something that may have
    /// resumed it there.
    pub(super) async fn keep_recorded_pause(&self, id: &str) {
        let recorded = self
            .inner
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .paused_devices
            .contains(&(LOCAL_DEVICE_HOST_ID.to_owned(), id.to_owned()));
        // A stop made by an agent is on the session before it is recorded.
        let paused = |s: Arc<AndroidBridgeSession>| s.level() == FenceLevel::Paused;
        let recorded = recorded || self.android_bridges.session(id).is_some_and(paused);
        if recorded && let Some(bridge) = self.phone_bridge() {
            bridge.pause_device(id).await;
        }
    }

    /// Greets the phone and publishes it. False when it is not usable.
    async fn connect_android_bridge(&self, id: &str, session: &Arc<AndroidBridgeSession>) -> bool {
        let health = match session.health().await {
            Ok(health) if !health.revoked => health,
            Ok(_) => return false,
            Err(err) => {
                tracing::info!(device = %id, code = %err.code, "companion phone refused");
                return false;
            }
        };
        let bridges = &self.android_bridges;
        let _change = bridges.change.lock().await;
        // Support may have been turned off, or the pairing removed, while the phone answered.
        let Some(allowed) = bridges.pairings.control(id) else {
            return false;
        };
        let row = row_of(id, &health);
        {
            let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            if guard.shutting_down || !guard.config.enable_device_support {
                return false;
            }
            if let Some(old) = bridges.sessions().insert(id.to_owned(), session.clone()) {
                old.close(DisconnectCause::Replaced);
            }
            bridges.away().remove(id);
            guard.android_bridge_rows.retain(|d| d.id != id);
            guard.android_bridge_rows.push(row.clone());
            let key = (LOCAL_DEVICE_HOST_ID.to_owned(), id.to_owned());
            if allowed {
                guard
                    .android_control_grants
                    .insert(key.clone(), Some(bridge_identity(id)));
            }
            // A pause a person made here while the phone was away still holds.
            if guard.paused_devices.contains(&key) {
                session.raise_pause();
            }
        }
        self.publish(true, |cur, _| cur.clone());
        if let Some(registrar) = bridges.registrar() {
            register(&*registrar, &row, session).await;
        }
        session.set_registered();
        self.keep_recorded_pause(id).await;
        tracing::info!(device = %id, "companion phone connected");
        true
    }

    /// Follows the phone's pauses until it revokes this host or the connection ends. The session's
    /// own fence is already up when this runs; here the rest of the host learns about it.
    async fn follow_android_bridge(&self, id: &str, session: &AndroidBridgeSession) {
        let mut seen = FenceMark::START;
        loop {
            seen = session.level_changed(seen).await;
            match seen.level {
                FenceLevel::Open => {}
                FenceLevel::Paused => self.record_phone_pause(id, session).await,
                FenceLevel::Revoked | FenceLevel::Closed => return,
            }
        }
    }

    async fn disconnect_android_bridge(&self, id: &str, session: &Arc<AndroidBridgeSession>) {
        let bridges = &self.android_bridges;
        let _change = bridges.change.lock().await;
        {
            // Lock order: the service state first, then the sessions, as in connecting.
            let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            let mut sessions = bridges.sessions();
            if !sessions.get(id).is_some_and(|s| Arc::ptr_eq(s, session)) {
                return;
            }
            sessions.remove(id);
            bridges.away().insert(
                id.to_owned(),
                session.cause().unwrap_or(DisconnectCause::LinkDropped),
            );
            guard.android_bridge_rows.retain(|d| d.id != id);
            guard
                .android_control_grants
                .remove(&(LOCAL_DEVICE_HOST_ID.to_owned(), id.to_owned()));
        }
        if let Some(registrar) = bridges.registrar() {
            registrar.unregister_companion(id).await;
        }
        self.publish(true, |cur, _| cur.clone());
        let cause = session.cause().unwrap_or(DisconnectCause::LinkDropped);
        tracing::info!(device = %id, cause = cause.subcode(), "companion phone disconnected");
    }

    /// Ends the pairing: the phone cannot connect again until a person pairs it again.
    async fn forget_android_bridge(&self, id: &str) {
        let _change = self.android_bridges.change.lock().await;
        // Another connection with the same pairing ends with it.
        if let Some(session) = self.android_bridges.session(id) {
            session.close(DisconnectCause::RevokedOnPhone);
        }
        self.android_bridges.replies().remove(id);
        if let Err(err) = self.android_bridges.pairings.remove(id) {
            tracing::warn!(device = %id, reason = %err.reason, "a revoked companion phone is still on disk");
        }
        self.end_bridge_control(id).await;
        self.inner
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .paused_devices
            .remove(&(LOCAL_DEVICE_HOST_ID.to_owned(), id.to_owned()));
    }

    async fn end_bridge_control(&self, id: &str) {
        self.inner
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .android_control_grants
            .remove(&(LOCAL_DEVICE_HOST_ID.to_owned(), id.to_owned()));
        self.publish(false, |cur, _| cur.clone());
        self.revoke_phone_control(&[id.to_owned()]).await;
    }

    /// A person removes a companion phone. The phone is told when it is connected.
    pub async fn unpair_android_bridge(&self, device_id: &str) -> Result<(), DeviceError> {
        let bridges = &self.android_bridges;
        if let Some(session) = bridges.session(device_id) {
            session.set_live_epoch(None);
        }
        let (session, known, removed) = {
            let _change = bridges.change.lock().await;
            let session = bridges.session(device_id);
            let known = bridges.pairings.control(device_id).is_some();
            let removed = bridges.pairings.remove(device_id);
            bridges.replies().remove(device_id);
            self.end_bridge_control(device_id).await;
            (session, known, removed)
        };
        if let Some(session) = session {
            session.will_end(DisconnectCause::Unpaired);
            let _ = session.send_revoke_all().await;
            session.close(DisconnectCause::Unpaired);
        }
        if !known {
            return Err(DeviceError::not_found(LOCAL_DEVICE_HOST_ID, device_id));
        }
        removed.map(|_| ())
    }

    /// Where companion phones' drivers go. Phones that connected earlier are handed over at once.
    pub async fn attach_companion_registrar(&self, registrar: Arc<dyn CompanionDriverRegistrar>) {
        let bridges = &self.android_bridges;
        let _change = bridges.change.lock().await;
        *bridges.registrar.write().unwrap_or_else(|p| p.into_inner()) = Some(registrar.clone());
        let rows = self
            .inner
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .android_bridge_rows
            .clone();
        for row in rows {
            if let Some(session) = bridges.session(&row.id) {
                register(&*registrar, &row, &session).await;
            }
        }
    }

    pub(super) fn is_android_bridge(&self, device_id: &str) -> bool {
        is_android_bridge_id(device_id)
    }

    pub(super) fn android_bridge_session(
        &self,
        device_id: &str,
    ) -> Option<Arc<AndroidBridgeSession>> {
        self.android_bridges.session(device_id)
    }

    /// Ends every connection (device support off, shutdown). The rows leave with the next publish.
    pub(super) fn close_android_bridges(&self) {
        let sessions: Vec<_> = self.android_bridges.sessions().values().cloned().collect();
        self.inner
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .android_bridge_rows
            .clear();
        for session in sessions {
            session.close(DisconnectCause::ClosedByHost);
        }
    }

    /// A person turned agent control of a companion phone on or off. The choice stays with the
    /// pairing, so it holds when the phone connects again. It never touches a USB phone's grant.
    pub(super) async fn set_android_bridge_control(
        &self,
        device_id: &str,
        allow: bool,
    ) -> Result<DeviceServiceState, DeviceError> {
        self.require_bridge_support()?;
        if !allow && let Some(session) = self.android_bridges.session(device_id) {
            session.set_live_epoch(None);
        }
        let _change = self.android_bridges.change.lock().await;
        if !allow {
            // Nothing already waiting goes out, whether or not the choice can be saved.
            if let Some(session) = self.android_bridges.session(device_id) {
                session.set_live_epoch(None);
            }
            self.end_bridge_control(device_id).await;
        }
        self.android_bridges
            .pairings
            .set_control(device_id, allow)?;
        if allow {
            let connected = self.android_bridges.session(device_id).is_some();
            if connected {
                self.inner
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .android_control_grants
                    .insert(
                        (LOCAL_DEVICE_HOST_ID.to_owned(), device_id.to_owned()),
                        Some(bridge_identity(device_id)),
                    );
            }
        }
        Ok(self.publish(false, |cur, _| cur.clone()))
    }

    /// Raises the phone's fence for a pause made here, before anything else of the pause runs. It
    /// always counts as a new pause, so a resume still under way comes to nothing. Returns the
    /// session to tell, when the phone does not know yet.
    pub(super) fn raise_android_bridge_pause(
        &self,
        device_id: &str,
    ) -> Option<Arc<AndroidBridgeSession>> {
        let session = self.android_bridges.session(device_id)?;
        let phone_knows = session.level() != FenceLevel::Open;
        session.raise_pause();
        (!phone_knows).then_some(session)
    }

    /// Starts a person's resume of a connected companion phone.
    pub(super) fn begin_android_bridge_resume(&self, device_id: &str) -> Option<BridgeResume> {
        let session = self.android_bridges.session(device_id)?;
        Some(BridgeResume::begin(device_id, session))
    }

    /// Lifts the pause of a companion phone. The caller holds the service state and clears the
    /// recorded pause under the same lock, so a pause lands either before this and stops it, or
    /// after it and stays.
    pub(super) fn finish_android_bridge_resume(
        &self,
        device_id: &str,
        resume: Option<&BridgeResume>,
    ) -> Result<(), DeviceError> {
        let current = self.android_bridges.session(device_id);
        let done = match (resume, current) {
            (None, None) => true,
            (Some(resume), Some(current)) => {
                resume.registered
                    && Arc::ptr_eq(&resume.session, &current)
                    && current.finish_resume(resume.pauses)
            }
            // It connected or left since the person asked.
            _ => false,
        };
        if done {
            return Ok(());
        }
        Err(DeviceError::operation_failed(
            "resume device",
            "paused_again",
            "The phone was paused again, or its connection changed. It stays paused.",
            true,
        ))
    }

    /// The connected companion phones that are paused, each with the resume a person asks for now.
    pub(super) fn begin_android_bridge_resumes(&self) -> Vec<BridgeResume> {
        self.android_bridges
            .sessions()
            .iter()
            .filter(|(_, session)| session.level() == FenceLevel::Paused)
            .map(|(id, session)| BridgeResume::begin(id, session.clone()))
            .collect()
    }

    /// Finishes these resumes without making the caller wait for the phones' answers. A phone that
    /// refuses, or does not answer, stays paused.
    pub(super) fn finish_resumes_later(&self, resumes: Vec<BridgeResume>) {
        for resume in resumes {
            let Some(service) = self.android_bridges.service() else {
                return;
            };
            tokio::spawn(async move {
                let id = resume.device_id.clone();
                if let Err(err) = service.resume_device_from(None, &id, Some(resume)).await {
                    tracing::info!(device = %id, reason = %err.reason, "companion phone stays paused");
                }
            });
        }
    }

    /// Part of an emergency stop: blocks input, and any resume that is still under way.
    pub(super) fn raise_all_android_bridge_pauses(&self) {
        for session in self.android_bridges.sessions().values() {
            session.raise_pause();
        }
    }

    /// The device session of a companion phone, or `None` for any other device.
    pub(super) async fn open_android_bridge(
        &self,
        input: &DeviceOpenInput,
    ) -> Option<Result<DeviceSession, DeviceError>> {
        if !is_android_bridge_id(&input.device_id) {
            return None;
        }
        if self.android_bridges.session(&input.device_id).is_none() {
            return Some(Err(DeviceError::not_found(
                LOCAL_DEVICE_HOST_ID,
                &input.device_id,
            )));
        }
        let session = DeviceSession {
            thread_id: input.thread_id.clone(),
            host_id: LOCAL_DEVICE_HOST_ID.to_owned(),
            device_id: input.device_id.clone(),
            platform: DevicePlatform::Android,
            opened_at: crate::util::now_rfc3339(),
        };
        Some(self.register_session(LOCAL_DEVICE_HOST_ID, session).await)
    }

    /// The latest picture of a companion phone as a bare JPEG.
    pub(super) async fn android_bridge_picture(
        &self,
        device_id: &str,
    ) -> Result<(u32, u32, Vec<u8>), DeviceError> {
        self.bridge_session(device_id)?
            .screenshot()
            .await
            .map_err(|e| bridge_error(&e))
    }

    fn bridge_session(&self, device_id: &str) -> Result<Arc<AndroidBridgeSession>, DeviceError> {
        self.require_bridge_support()?;
        let bridges = &self.android_bridges;
        bridges.session(device_id).ok_or_else(|| {
            let cause = bridges.away().get(device_id).copied();
            cause.map_or_else(
                || DeviceError::not_found(LOCAL_DEVICE_HOST_ID, device_id),
                away_error,
            )
        })
    }

    /// What every notification call of an agent needs: agents may use devices in this project, the
    /// thread opened this phone, and neither a pause nor an emergency stop is on.
    async fn admit_bridge_thread(
        &self,
        thread_id: &str,
        project_id: Option<&str>,
        device_id: &str,
    ) -> Result<Arc<AndroidBridgeSession>, DeviceError> {
        let session = self.bridge_session(device_id)?;
        let denied =
            |reason: &str, message: &str| Err(DeviceError::permission_denied(reason, message));
        if !self.agent_access_allowed_for(project_id).await {
            return denied(
                "device_agent_access_disabled",
                "Agent device access is off for this thread.",
            );
        }
        let state = self.state().await;
        let opened = state
            .sessions
            .iter()
            .any(|s| s.thread_id == thread_id && s.device_id == device_id);
        if !opened {
            return denied("device_not_open", "Open this phone with device.open first.");
        }
        let paused = state
            .devices
            .iter()
            .any(|d| d.id == device_id && d.paused == Some(true));
        let stopped = self
            .phone_bridge()
            .is_some_and(|b| b.is_emergency_stopped() || b.is_device_stopped(device_id));
        if paused || stopped || session.level() != FenceLevel::Open {
            return denied("device_paused", "This phone is paused.");
        }
        Ok(session)
    }

    /// The notifications of a companion phone, for a thread that opened it.
    pub async fn android_bridge_notifications(
        &self,
        thread_id: &str,
        project_id: Option<&str>,
        device_id: &str,
    ) -> Result<Vec<BridgeNotification>, DeviceError> {
        let session = self
            .admit_bridge_thread(thread_id, project_id, device_id)
            .await?;
        session.notifications().await.map_err(|e| bridge_error(&e))
    }

    /// Replies to a notification of a companion phone. It needs what a tap needs: control turned on
    /// by a person and this thread's own control lease from the phone engine, which fences the reply.
    pub async fn android_bridge_notification_reply(
        &self,
        thread_id: &str,
        project_id: Option<&str>,
        device_id: &str,
        reply: AndroidNotificationReply,
    ) -> Result<ReplyStatus, DeviceError> {
        let session = self
            .admit_bridge_thread(thread_id, project_id, device_id)
            .await?;
        let allowed = self
            .inner
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .android_control_grants
            .contains_key(&(LOCAL_DEVICE_HOST_ID.to_owned(), device_id.to_owned()));
        if !allowed {
            return Err(DeviceError::permission_denied(
                "control_disabled",
                "This phone is read-only. Turn on control in the Device panel first.",
            ));
        }
        let lease = match self.phone_bridge() {
            Some(bridge) => bridge.admit_control(device_id, thread_id).await,
            None => Err("phone_engine_unavailable"),
        };
        let epoch = lease.map_err(|code| {
            DeviceError::permission_denied(
                code,
                "This thread does not control the phone right now. Claim control first.",
            )
        })?;
        session
            .reply(reply, epoch)
            .await
            .map_err(|e| bridge_error(&e))
    }
}

impl BridgeResume {
    pub(super) fn device_id(&self) -> &str {
        &self.device_id
    }

    /// Asks the phone. A pause pressed on the phone can only be lifted there: the phone then refuses
    /// and it stays paused here as well.
    pub(super) async fn ask(&self) -> Result<(), DeviceError> {
        self.session.ask_resume().await.map_err(|err| {
            if err.code == "paused" {
                paused_on_phone()
            } else {
                bridge_error(&err)
            }
        })
    }
}

/// Stands where an adb phone has its hardware serial, so a revoke of an adb phone reads a companion
/// phone as a different one.
fn bridge_identity(device_id: &str) -> String {
    format!("android-bridge:{device_id}")
}

async fn register(
    registrar: &dyn CompanionDriverRegistrar,
    row: &DeviceSummary,
    session: &Arc<AndroidBridgeSession>,
) {
    let descriptor = DeviceDescriptor {
        device_id: row.id.clone(),
        host_id: LOCAL_DEVICE_HOST_ID.to_owned(),
        platform: Platform::PhysicalAndroid,
        name: row.name.clone(),
        os_version: row.version.clone(),
        transport: ANDROID_BRIDGE_TRANSPORT.to_owned(),
        locked: row.locked,
        orientation: Orientation::Portrait,
        scale_factor: 1.0,
        scale_factor_estimated: true,
    };
    let driver = AndroidBridgeDriver::new(descriptor.clone(), session.clone());
    registrar
        .register_companion(descriptor, Arc::new(driver))
        .await;
}

/// Ends the connection when the phone stops answering.
async fn heartbeat(session: Arc<AndroidBridgeSession>) {
    let mut missing = MissingServices::default();
    loop {
        tokio::time::sleep(HEARTBEAT).await;
        match session.health().await {
            Ok(health) => note_missing(&mut missing, health.missing_services()),
            Err(err) if err.code != "busy" => {
                session.close(DisconnectCause::HeartbeatLost);
                return;
            }
            _ => {}
        }
    }
}

/// Says once which service of the phone is away and why, and once that it is back.
fn note_missing(known: &mut MissingServices, now: MissingServices) {
    if *known != now {
        tracing::info!(
            accessibility = now
                .accessibility
                .map_or("connected", DisconnectCause::subcode),
            notifications = now
                .notifications
                .map_or("connected", DisconnectCause::subcode),
            screen = now.screen.unwrap_or("readable"),
            "companion phone services changed"
        );
        *known = now;
    }
}

#[cfg(test)]
#[path = "android_bridge_service_tests.rs"]
mod tests;
