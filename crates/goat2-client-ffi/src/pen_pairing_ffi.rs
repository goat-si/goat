//! Mobile Pen Phase 2 L2-A-wire: the `pairing` service group's Rust services for `GoatPenRs.Pairing` (Swift and Kotlin):
//! service invite pairing and its Checking probe, the machine identity read, device and Apple login, account
//! admission, the room key, the account room and push (`goat2_mobile_transport::svc`, L2-A-core).
//!
//! One [PenPairingService] per native module instance. Every export is synchronous (this crate's invariant: no async
//! UniFFI exports). A blocking export runs the core's future on the service's own lazy 2-worker Tokio runtime
//! (`goat-pen-pairing`) from the caller's thread, which must not be a runtime thread. Every export runs under
//! `catch_unwind`, and no lock is held across `block_on`, a foreign callback or a room `stop()`.
//!
//! Errors cross as [PenServiceError::Failed] with the JS error code the Go bridge used and a constant message built
//! from the error's kind: no peer text, URL, body, key, token, OS error text or panic payload ever crosses. The refusal
//! markers `ERR_PEN_UNLISTED` / `ERR_PEN_UNREGISTERED` come only from the node's authenticated refusal reason.
//!
//! [PenPairingService::shutdown] (the module's `OnDestroy`) closes admission, wakes every in-flight dial and blocking
//! call, releases every pairing stream and account room, and shuts the runtime down off its workers.

use futures_util::StreamExt;
use goat2_mobile_transport::pen::client::{
    CachedHints, PenDialOptions, dial_session, splice_pen_stream,
    upgrade_inner_websocket_with_cancel,
};
use goat2_mobile_transport::pen::identity::{PenIdentity, encode_b64url};
use goat2_mobile_transport::pen::noise::PqMode;
use goat2_mobile_transport::pen::pathrace::RelayWinnerCache;
use goat2_mobile_transport::pen::session::PenSession;
use goat2_mobile_transport::pen::wire::{ChannelTag, compiled_relays};
use goat2_mobile_transport::svc::login::{
    AccountAdmitRequest, LoginPolicy, admit_account_phone, poll_device_token, sign_in_with_apple,
    start_device_login,
};
use goat2_mobile_transport::svc::pairing::{
    ListedProbe, PairMethod, PairProbe, ProbeResult, ServicePair,
};
use goat2_mobile_transport::svc::push::{register_push_device, unregister_push_device};
use goat2_mobile_transport::svc::room::{
    AccountRoomListener, AccountRoomSub, RelayCredentialPolicy, RoomTimings, decode_room_key,
    fetch_account_room_key,
};
use std::collections::HashMap;
use std::future::Future;
use std::panic::AssertUnwindSafe;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;
use tokio::runtime::{Builder as RuntimeBuilder, Handle, Runtime};
use tokio::sync::Notify;
use tokio_tungstenite::tungstenite::Message as WsMessage;
use tokio_tungstenite::tungstenite::protocol::CloseFrame;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
use zeroize::{Zeroize, Zeroizing};

#[path = "pen_pairing_ffi_records.rs"]
mod records;
pub use records::*;
use records::{fault, invalid, shut_down};

#[path = "pen_pairing_ffi_errors.rs"]
mod errors;
pub use errors::dial_failure;
use errors::{
    admission_json, admit_failure, apple_failure, decode_key_32, identity_from_key, login_failure,
    one_line, pair_open_failure, pair_request_failure, push_failure, room_failure,
    room_key_failure, safe_room_event_message, timeout_of,
};

/// The longest bound a caller may give one call (the Go bridge's `checkTimeout`: 1..=120000 ms).
pub const MAX_PEN_SERVICE_TIMEOUT_MS: u64 = 120_000;
/// At most this many direct addresses per dial (the Go bridge's `checkNode`).
pub const MAX_PEN_SERVICE_DIRECT: u32 = 16;
/// Hard cap on simultaneously open pairing streams per `PenPairingService`.
pub const MAX_OPEN_PAIRINGS: usize = 32;
/// Hard cap on simultaneously subscribed account rooms per `PenPairingService`.
pub const MAX_OPEN_ACCOUNT_ROOMS: usize = 32;
const RUNTIME_SHUTDOWN_TIMEOUT: Duration = Duration::from_millis(500);
const FIRST_FRAME_CLOSE_TIMEOUT: Duration = Duration::from_secs(2);

/// The JS error codes (the Go bridge's).
pub mod codes {
    pub const REFUSED: &str = "ERR_PEN_REFUSED";
    pub const OVER_CAP: &str = "ERR_PEN_OVER_CAP";
    pub const OPEN: &str = "ERR_PEN_OPEN";
    pub const PAIR_REQUEST: &str = "ERR_PEN_PAIR_REQUEST";
    pub const ACCOUNT_LOGIN: &str = "ERR_PEN_ACCOUNT_LOGIN";
    pub const APPLE_SIGN_IN: &str = "ERR_PEN_APPLE_SIGN_IN";
    pub const ACCOUNT_ROOM: &str = "ERR_PEN_ACCOUNT_ROOM";
    pub const PUSH: &str = "ERR_PEN_PUSH";
    pub const INVALID_ARGUMENT: &str = "ERR_PEN_INVALID_ARGUMENT";
    /// A Rust fault (a caught panic, an internal failure): JS latches the group back to Go.
    pub const RS_FAULT: &str = "ERR_PEN_RS_FAULT";
    pub const RS_SHUT_DOWN: &str = "ERR_PEN_RS_SHUT_DOWN";
}

/// The one Apple sign-in failure text: provider answers can carry credentials, so no failure is told apart.
pub const APPLE_SIGN_IN_FAILED: &str = "Apple sign-in could not be completed.";

/// Account room events, called by Rust from its own task, in order, one room at a time. Keep them short.
#[uniffi::export(with_foreign)]
pub trait PenAccountRoomEvents: Send + Sync {
    fn on_presence(&self, room_id: String, snapshot_json: String);
    fn on_state(&self, room_id: String, state: String);
    fn on_error(&self, room_id: String, message: String);
}

fn phone_identity(id: &PenIdentity, with_key: bool) -> PenPhoneIdentity {
    PenPhoneIdentity {
        node_id: id.node_id(),
        noise_pub_b64: id.noise_pub_b64(),
        sign_pub_b64: id.sign_pub_b64(),
        noise_key_b64: with_key.then(|| encode_b64url(id.noise_priv())),
    }
}

/// A new phone identity: a fresh noise key and the signing key derived from it (the only key the phone stores).
#[uniffi::export]
pub fn pen_pairing_new_identity() -> Result<PenPhoneIdentity, PenServiceError> {
    guard(None, || {
        let seed = PenIdentity::generate().map_err(|_| fault("identity generation failed"))?;
        let noise = Zeroizing::new(*seed.noise_priv());
        let id = PenIdentity::from_phone_noise_key(*noise)
            .map_err(|_| fault("identity generation failed"))?;
        Ok(phone_identity(&id, true))
    })
}

/// The public half of a stored phone noise key.
#[uniffi::export]
pub fn pen_pairing_identity_from_noise_key(
    noise_key_b64: String,
) -> Result<PenPhoneIdentity, PenServiceError> {
    let noise_key_b64 = Zeroizing::new(noise_key_b64);
    guard(None, || {
        Ok(phone_identity(&identity_from_key(&noise_key_b64)?, false))
    })
}

/// An admission request whose assertion is zeroized when it drops, a panic's unwinding included.
struct AdmitRequestGuard(AccountAdmitRequest);

impl Drop for AdmitRequestGuard {
    fn drop(&mut self) {
        self.0.assertion_json.zeroize();
    }
}

fn guard<T>(
    shutdown: Option<&AtomicBool>,
    f: impl FnOnce() -> Result<T, PenServiceError>,
) -> Result<T, PenServiceError> {
    match std::panic::catch_unwind(AssertUnwindSafe(f)) {
        Ok(res) => res,
        // A panic while the runtime is being shut down is the shutdown, not a fault to latch on.
        Err(_) if shutdown.is_some_and(|s| s.load(Ordering::Acquire)) => Err(shut_down()),
        Err(_) => Err(fault("panic caught at the FFI boundary")),
    }
}

// ---- The service ----

#[derive(Default)]
struct Tables {
    runtime: Option<Runtime>,
    shutdown: bool,
    pairings: HashMap<String, Arc<ServicePair>>,
    rooms: HashMap<String, Arc<AccountRoomSub>>,
}

struct Inner {
    config: PenPairingConfig,
    tables: Mutex<Tables>,
    winners: Arc<RelayWinnerCache>,
    /// Wakes every in-flight dial and blocking call at shutdown (with `canceled`).
    cancel: Notify,
    canceled: AtomicBool,
    next_id: AtomicU64,
}

impl Inner {
    fn tables(&self) -> MutexGuard<'_, Tables> {
        // Nothing panics while holding the lock, and every table stays consistent at each step.
        self.tables.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// The pairing group's services for one native module instance.
#[derive(uniffi::Object)]
pub struct PenPairingService {
    inner: Arc<Inner>,
}

impl Drop for PenPairingService {
    fn drop(&mut self) {
        self.close_all();
    }
}

impl PenPairingService {
    fn channel(&self) -> ChannelTag {
        self.inner.config.channel.into()
    }

    fn login_policy(&self) -> LoginPolicy {
        LoginPolicy {
            allow_loopback_http: self.inner.config.allow_loopback,
        }
    }

    fn credential_policy(&self) -> RelayCredentialPolicy {
        RelayCredentialPolicy {
            channel: self.channel(),
            allow_loopback_http: self.inner.config.allow_loopback,
        }
    }

    fn next_id(&self, prefix: &str) -> String {
        format!(
            "{prefix}-{}",
            self.inner.next_id.fetch_add(1, Ordering::Relaxed) + 1
        )
    }

    fn guarded<T>(
        &self,
        f: impl FnOnce() -> Result<T, PenServiceError>,
    ) -> Result<T, PenServiceError> {
        // After shutdown every call fails the same way, whatever its arguments name.
        if self.inner.canceled.load(Ordering::Acquire) {
            return Err(shut_down());
        }
        guard(Some(&self.inner.canceled), f)
    }

    /// The runtime handle, made on first use; refused after shutdown.
    fn handle(&self) -> Result<Handle, PenServiceError> {
        let mut t = self.inner.tables();
        if t.shutdown {
            return Err(shut_down());
        }
        if let Some(rt) = &t.runtime {
            return Ok(rt.handle().clone());
        }
        let rt = RuntimeBuilder::new_multi_thread()
            .worker_threads(2)
            .thread_name("goat-pen-pairing")
            .enable_all()
            .build()
            .map_err(|_| fault("the runtime could not start"))?;
        let handle = rt.handle().clone();
        t.runtime = Some(rt);
        Ok(handle)
    }

    /// Run `fut` to its end on the service runtime from this (non-runtime) thread; shutdown ends it early.
    fn block<T>(
        &self,
        fut: impl Future<Output = Result<T, PenServiceError>>,
    ) -> Result<T, PenServiceError> {
        if Handle::try_current().is_ok() {
            return Err(fault("called from inside an async runtime"));
        }
        let handle = self.handle()?;
        let inner = &self.inner;
        handle.block_on(async {
            let stop = inner.cancel.notified();
            tokio::pin!(stop);
            stop.as_mut().enable();
            if inner.canceled.load(Ordering::Acquire) {
                return Err(shut_down());
            }
            tokio::select! {
                biased;
                () = &mut stop => Err(shut_down()),
                r = fut => r,
            }
        })
    }

    fn dial_options(
        &self,
        dial: &PenServiceDial,
        key: &str,
    ) -> Result<(PenDialOptions, PenIdentity), PenServiceError> {
        if !one_line(&dial.node_id) {
            return Err(invalid("node id"));
        }
        let remote = decode_key_32(&dial.remote_noise_pub_b64, "machine noise key")?;
        let identity = identity_from_key(key)?;
        if dial.relays.iter().any(|r| !one_line(r)) {
            return Err(invalid("relay"));
        }
        if dial.direct.len() > MAX_PEN_SERVICE_DIRECT as usize
            || dial.direct.iter().any(|d| !one_line(d))
        {
            return Err(invalid("direct address"));
        }
        if dial.relays.is_empty() && dial.direct.is_empty() {
            return Err(invalid("route (a relay or a direct address is required)"));
        }
        let timeout = timeout_of(dial.timeout_ms)?;
        let service = match dial.service.trim() {
            "" => "goat2".to_owned(),
            s if one_line(s) => s.to_owned(),
            _ => return Err(invalid("service")),
        };
        let config = &self.inner.config;
        Ok((
            PenDialOptions {
                channel: self.channel(),
                node_id: dial.node_id.trim().to_owned(),
                remote_noise_pub: *remote,
                relays: dial.relays.iter().map(|r| r.trim().to_owned()).collect(),
                direct: dial.direct.iter().map(|d| d.trim().to_owned()).collect(),
                service,
                ws_path: "/ws".to_owned(),
                pq_mode: PqMode::from(config.pq_mode),
                offer_rekey: true,
                ask_refusal: true,
                timeout,
                allow_loopback_direct: config.allow_loopback,
                enforce_relay_allowlist: config.enforce_relay_allowlist,
                fallback_relays: Vec::new(),
            },
            identity,
        ))
    }

    fn pairing(&self, id: &str) -> Result<Arc<ServicePair>, PenServiceError> {
        self.inner
            .tables()
            .pairings
            .get(id)
            .cloned()
            .ok_or_else(|| PenServiceError::new(codes::PAIR_REQUEST, "pairing: unknown pairing"))
    }

    fn room(&self, id: &str) -> Result<Arc<AccountRoomSub>, PenServiceError> {
        self.inner
            .tables()
            .rooms
            .get(id)
            .cloned()
            .ok_or_else(|| PenServiceError::new(codes::ACCOUNT_ROOM, "account room: unknown room"))
    }

    /// Release every stream and room and stop the runtime (idempotent). Nothing is called under the lock.
    fn close_all(&self) {
        let (runtime, pairings, rooms) = {
            let mut t = self.inner.tables();
            t.shutdown = true;
            (
                t.runtime.take(),
                std::mem::take(&mut t.pairings),
                std::mem::take(&mut t.rooms),
            )
        };
        self.inner.canceled.store(true, Ordering::Release);
        self.inner.cancel.notify_waiters();
        for pair in pairings.into_values() {
            pair.close();
        }
        for room in rooms.into_values() {
            room.stop();
        }
        if let Some(rt) = runtime {
            shutdown_runtime(rt);
        }
    }
}

/// Move the phone key out of a dial into a buffer zeroized on drop.
fn take_dial_key(mut dial: PenServiceDial) -> (PenServiceDial, Zeroizing<String>) {
    let key = Zeroizing::new(std::mem::take(&mut dial.local_noise_key_b64));
    (dial, key)
}

fn shutdown_runtime(rt: Runtime) {
    // Never shut a runtime down from one of its own workers (Tokio panics), and never make the caller wait on it.
    let slot = Arc::new(Mutex::new(Some(rt)));
    let worker_slot = Arc::clone(&slot);
    if std::thread::Builder::new()
        .name("goat-pen-pairing-drop".into())
        .spawn(move || {
            if let Some(rt) = worker_slot.lock().unwrap_or_else(|e| e.into_inner()).take() {
                rt.shutdown_timeout(RUNTIME_SHUTDOWN_TIMEOUT);
            }
        })
        .is_err()
        && let Some(rt) = slot.lock().unwrap_or_else(|e| e.into_inner()).take()
    {
        if Handle::try_current().is_ok() {
            rt.shutdown_background();
        } else {
            rt.shutdown_timeout(RUNTIME_SHUTDOWN_TIMEOUT);
        }
    }
}

/// Forwards a room's events to the foreign sink under its room id; a failing or panicking sink is contained.
struct RoomEvents {
    room_id: String,
    sink: Arc<dyn PenAccountRoomEvents>,
}

impl RoomEvents {
    fn call(&self, f: impl FnOnce(&dyn PenAccountRoomEvents, String)) {
        let _ = std::panic::catch_unwind(AssertUnwindSafe(|| f(&*self.sink, self.room_id.clone())));
    }
}

impl AccountRoomListener for RoomEvents {
    fn on_presence(&self, snapshot_json: String) {
        self.call(|s, id| s.on_presence(id, snapshot_json));
    }
    fn on_state(&self, state: String) {
        self.call(|s, id| s.on_state(id, state));
    }
    fn on_error(&self, message: String) {
        let message = safe_room_event_message(&message);
        self.call(|s, id| s.on_error(id, message));
    }
}

#[uniffi::export]
impl PenPairingService {
    #[uniffi::constructor]
    pub fn new(config: PenPairingConfig) -> Arc<Self> {
        Arc::new(Self {
            inner: Arc::new(Inner {
                config,
                tables: Mutex::new(Tables::default()),
                winners: Arc::new(RelayWinnerCache::new()),
                cancel: Notify::new(),
                canceled: AtomicBool::new(false),
                next_id: AtomicU64::new(0),
            }),
        })
    }

    /// This build's relay list for the channel (the checked-in files Go reads too).
    pub fn compiled_relays(&self) -> Vec<String> {
        compiled_relays(self.channel())
    }

    /// Dial a service invite pairing (Go bridge `pair`).
    pub fn pair_open(
        &self,
        dial: PenServiceDial,
        invite_secret_b64: String,
    ) -> Result<PenPairingOpened, PenServiceError> {
        let (dial, dial_key) = take_dial_key(dial);
        let invite_secret_b64 = Zeroizing::new(invite_secret_b64);
        self.guarded(|| {
            if self.inner.tables().pairings.len() >= MAX_OPEN_PAIRINGS {
                return Err(PenServiceError::new(
                    codes::PAIR_REQUEST,
                    "pairing: too many open pairing streams",
                ));
            }
            let secret = decode_key_32(&invite_secret_b64, "invite secret")?;
            let (opts, identity) = self.dial_options(&dial, &dial_key)?;
            let inner = &self.inner;
            let pair = self.block(async {
                ServicePair::open(
                    &opts,
                    &identity,
                    &inner.winners,
                    &CachedHints::default(),
                    &inner.cancel,
                    &inner.canceled,
                    &opts.service,
                    secret,
                )
                .await
                .map_err(pair_open_failure)
            })?;
            let pair = Arc::new(pair);
            let opened = PenPairingOpened {
                pairing_id: self.next_id("pp"),
                code: pair.code().to_owned(),
                sas_b64: pair.sas_b64(),
                handshake_hash_b64: encode_b64url(&pair.handshake_hash()),
            };
            let mut t = inner.tables();
            if t.shutdown {
                drop(t);
                pair.close();
                return Err(shut_down());
            }
            if t.pairings.len() >= MAX_OPEN_PAIRINGS {
                drop(t);
                pair.close();
                return Err(PenServiceError::new(
                    codes::PAIR_REQUEST,
                    "pairing: too many open pairing streams",
                ));
            }
            t.pairings.insert(opened.pairing_id.clone(), pair);
            Ok(opened)
        })
    }

    /// One request on an open pairing stream (Go `Pairing.Request`): GET or POST, at most 8 MiB answered.
    pub fn pair_request(
        &self,
        pairing_id: String,
        method: String,
        path: String,
        body: String,
        timeout_ms: u64,
    ) -> Result<PenPairingResponse, PenServiceError> {
        let body = Zeroizing::new(body);
        self.guarded(|| {
            let method = PairMethod::parse(&method).map_err(|_| invalid("method"))?;
            let timeout = timeout_of(timeout_ms)?;
            let pair = self.pairing(&pairing_id)?;
            let resp = self.block(async {
                pair.request(method, &path, &body, timeout)
                    .await
                    .map_err(pair_request_failure)
            })?;
            Ok(PenPairingResponse {
                status: resp.status,
                body: String::from_utf8_lossy(&resp.body).into_owned(),
            })
        })
    }

    /// Close a pairing stream (idempotent; an unknown id is already closed). A request in flight fails.
    pub fn pair_close(&self, pairing_id: String) {
        let _ = self.guarded(|| {
            let pair = self.inner.tables().pairings.remove(&pairing_id);
            if let Some(pair) = pair {
                pair.close();
            }
            Ok(())
        });
    }

    /// One Checking probe of a pending key: true when the node issued it a session (listed dial and inner WebSocket
    /// upgrade, then closed with 1000), false otherwise (any failure counts as not issued, as in pairingFlow).
    pub fn pair_probe(
        &self,
        dial: PenServiceDial,
        ws_path: String,
    ) -> Result<bool, PenServiceError> {
        let (dial, dial_key) = take_dial_key(dial);
        self.guarded(|| {
            if !ws_path.starts_with('/') || !one_line(&ws_path) {
                return Err(invalid("path"));
            }
            let (opts, identity) = self.dial_options(&dial, &dial_key)?;
            let probe = ListedProbe {
                service: opts.service.clone(),
                opts,
                identity: Arc::new(identity),
                winners: Arc::clone(&self.inner.winners),
                cached: CachedHints::default(),
                ws_path,
            };
            self.block(async { Ok(matches!(probe.probe().await, ProbeResult::Issued { .. })) })
        })
    }

    /// The machine's first frame for this listed key (its `phone_hello`): listed dial, inner WebSocket upgrade, the
    /// first text frame, then a normal close. The whole read is bounded by `timeout_ms`.
    pub fn pair_read_first_frame(
        &self,
        dial: PenServiceDial,
        ws_path: String,
        timeout_ms: u64,
    ) -> Result<String, PenServiceError> {
        let (dial, dial_key) = take_dial_key(dial);
        self.guarded(|| {
            if !ws_path.starts_with('/') || !one_line(&ws_path) {
                return Err(invalid("path"));
            }
            let total = timeout_of(timeout_ms)?;
            let (opts, identity) = self.dial_options(&dial, &dial_key)?;
            let inner = &self.inner;
            self.block(async {
                let read = async {
                    let session = PenSession::Listed {
                        service: opts.service.clone(),
                        ask_refusal: true,
                    };
                    let started = tokio::time::Instant::now();
                    let dialed = dial_session(
                        &opts,
                        &session,
                        &identity,
                        &inner.winners,
                        &CachedHints::default(),
                        &inner.cancel,
                        &inner.canceled,
                    )
                    .await
                    .map_err(|e| dial_failure(&e))?;
                    let (io, _closed) = splice_pen_stream(dialed.link, dialed.session);
                    let left = total.saturating_sub(started.elapsed());
                    let mut ws = upgrade_inner_websocket_with_cancel(
                        io,
                        &opts.node_id,
                        &ws_path,
                        left.max(Duration::from_millis(1)),
                        &inner.cancel,
                        &inner.canceled,
                    )
                    .await
                    .map_err(|e| dial_failure(&e))?;
                    let first = loop {
                        match ws.next().await {
                            Some(Ok(WsMessage::Text(t))) => break Ok(t.as_str().to_owned()),
                            Some(Ok(
                                WsMessage::Ping(_) | WsMessage::Pong(_) | WsMessage::Frame(_),
                            )) => {}
                            Some(Ok(WsMessage::Binary(_))) => {
                                break Err(PenServiceError::new(
                                    codes::OPEN,
                                    "ERR_PEN_OPEN: the first frame is not text",
                                ));
                            }
                            Some(Ok(WsMessage::Close(frame))) => {
                                let code = frame.map_or(1005, |f| u16::from(f.code));
                                break Err(PenServiceError::new(
                                    codes::OPEN,
                                    format!("ERR_PEN_OPEN: closed before the first frame ({code})"),
                                ));
                            }
                            Some(Err(_)) | None => {
                                break Err(PenServiceError::new(
                                    codes::OPEN,
                                    "ERR_PEN_OPEN: closed before the first frame (1006)",
                                ));
                            }
                        }
                    };
                    // Close normally without making the caller wait for the close handshake.
                    tokio::spawn(async move {
                        let _ = tokio::time::timeout(FIRST_FRAME_CLOSE_TIMEOUT, async {
                            let close = CloseFrame {
                                code: CloseCode::Normal,
                                reason: "".into(),
                            };
                            if ws.close(Some(close)).await.is_ok() {
                                while let Some(Ok(_)) = ws.next().await {}
                            }
                        })
                        .await;
                    });
                    first
                };
                tokio::time::timeout(total, read).await.unwrap_or_else(|_| {
                    Err(PenServiceError::new(
                        codes::OPEN,
                        "ERR_PEN_OPEN: timed out (4408)",
                    ))
                })
            })
        })
    }

    /// Start a device login; the Go bridge's JSON (`MobileDeviceLoginStart`).
    pub fn start_device_login(
        &self,
        noise_key_b64: String,
        login_url: String,
        provider: String,
        device_name: String,
        timeout_ms: u64,
    ) -> Result<String, PenServiceError> {
        let noise_key_b64 = Zeroizing::new(noise_key_b64);
        self.guarded(|| {
            let identity = identity_from_key(&noise_key_b64)?;
            let timeout = timeout_of(timeout_ms)?;
            let policy = self.login_policy();
            self.block(async {
                start_device_login(
                    &identity,
                    &login_url,
                    &provider,
                    &device_name,
                    timeout,
                    policy,
                )
                .await
                .map(|s| String::clone(&s.to_bridge_json()))
                .map_err(login_failure)
            })
        })
    }

    /// Poll a device login once; the Go bridge's JSON (`encodeMobileDeviceTokenResult`).
    pub fn poll_device_token(
        &self,
        noise_key_b64: String,
        login_url: String,
        device_code: String,
        timeout_ms: u64,
    ) -> Result<String, PenServiceError> {
        let noise_key_b64 = Zeroizing::new(noise_key_b64);
        let device_code = Zeroizing::new(device_code);
        self.guarded(|| {
            let identity = identity_from_key(&noise_key_b64)?;
            let timeout = timeout_of(timeout_ms)?;
            let (policy, channel) = (self.login_policy(), self.channel());
            self.block(async {
                poll_device_token(
                    &identity,
                    &login_url,
                    &device_code,
                    timeout,
                    policy,
                    channel,
                )
                .await
                .map(|p| String::clone(&p.to_bridge_json()))
                .map_err(login_failure)
            })
        })
    }

    /// Exchange a native Apple credential; the Go bridge's JSON. Every failure is the same opaque error.
    // discipline-allow: suppression-reason the exchange takes the Go bridge's SignInWithApple arguments
    #[allow(clippy::too_many_arguments)]
    pub fn sign_in_with_apple(
        &self,
        noise_key_b64: String,
        login_url: String,
        device_name: String,
        identity_token: String,
        authorization_code: String,
        nonce: String,
        timeout_ms: u64,
    ) -> Result<String, PenServiceError> {
        let noise_key_b64 = Zeroizing::new(noise_key_b64);
        let (identity_token, authorization_code, nonce) = (
            Zeroizing::new(identity_token),
            Zeroizing::new(authorization_code),
            Zeroizing::new(nonce),
        );
        let out = self.guarded(|| {
            let identity = identity_from_key(&noise_key_b64).map_err(|_| apple_failure())?;
            let timeout = timeout_of(timeout_ms).map_err(|_| apple_failure())?;
            let (policy, channel) = (self.login_policy(), self.channel());
            self.block(async {
                sign_in_with_apple(
                    &identity,
                    &login_url,
                    &device_name,
                    &identity_token,
                    &authorization_code,
                    &nonce,
                    timeout,
                    policy,
                    channel,
                )
                .await
                .map(|s| String::clone(&s.to_bridge_json()))
                .map_err(|_| apple_failure())
            })
        });
        // A shutdown or a fault keeps its own code (JS latches on a fault); every other failure is opaque.
        out.map_err(|e| match e.code() {
            codes::RS_FAULT | codes::RS_SHUT_DOWN => e,
            _ => apple_failure(),
        })
    }

    /// Ask a machine to admit this phone to its account (Pen kind 0x04); the Go bridge's JSON
    /// (`AccountPhoneAdmitResult`: requestId, code, machineName, nodeId, noisePub, expiresAt).
    pub fn request_account_phone_admit(
        &self,
        dial: PenServiceDial,
        assertion_json: String,
        device_name: String,
        platform: String,
    ) -> Result<String, PenServiceError> {
        let (dial, dial_key) = take_dial_key(dial);
        let mut assertion_json = Zeroizing::new(assertion_json);
        self.guarded(|| {
            if assertion_json.trim().is_empty() {
                return Err(invalid("assertion"));
            }
            let (opts, identity) = self.dial_options(&dial, &dial_key)?;
            let request = AdmitRequestGuard(AccountAdmitRequest {
                assertion_json: std::mem::take(&mut *assertion_json),
                device_name,
                platform,
            });
            let inner = &self.inner;
            let admitted = self.block(async {
                admit_account_phone(
                    &opts,
                    &identity,
                    &inner.winners,
                    &CachedHints::default(),
                    &inner.cancel,
                    &inner.canceled,
                    &request.0,
                )
                .await
                .map_err(admit_failure)
            })?;
            Ok(admission_json(&admitted))
        })
    }

    /// `GET /api/account/room-key` over a listed session, in memory; the Go bridge's JSON
    /// (`AccountRoomKeyFetchResult`).
    pub fn fetch_account_room_key(&self, dial: PenServiceDial) -> Result<String, PenServiceError> {
        let (dial, dial_key) = take_dial_key(dial);
        self.guarded(|| {
            let (opts, identity) = self.dial_options(&dial, &dial_key)?;
            let inner = &self.inner;
            self.block(async {
                fetch_account_room_key(
                    &opts,
                    &identity,
                    &inner.winners,
                    &CachedHints::default(),
                    &inner.cancel,
                    &inner.canceled,
                    &opts.service,
                    opts.timeout,
                )
                .await
                .map(|rk| String::clone(&rk.to_bridge_json()))
                .map_err(room_key_failure)
            })
        })
    }

    /// Subscribe to the account's room; events go to `events` under the returned room id, the first ones possibly
    /// before this returns. A non-empty `entitlement` goes only to an approved relay origin.
    pub fn subscribe_account_room(
        &self,
        noise_key_b64: String,
        account_id: String,
        room_key_b64: String,
        relay_url: String,
        entitlement: String,
        events: Arc<dyn PenAccountRoomEvents>,
    ) -> Result<String, PenServiceError> {
        let noise_key_b64 = Zeroizing::new(noise_key_b64);
        let (room_key_b64, entitlement) =
            (Zeroizing::new(room_key_b64), Zeroizing::new(entitlement));
        self.guarded(|| {
            if self.inner.tables().rooms.len() >= MAX_OPEN_ACCOUNT_ROOMS {
                return Err(PenServiceError::new(
                    codes::ACCOUNT_ROOM,
                    "account room: too many open rooms",
                ));
            }
            let identity = identity_from_key(&noise_key_b64)?;
            let room_key = decode_room_key(&room_key_b64).map_err(|_| invalid("room key"))?;
            let handle = self.handle()?;
            let room_id = self.next_id("ar");
            let listener = Arc::new(RoomEvents {
                room_id: room_id.clone(),
                sink: events,
            });
            let sub = AccountRoomSub::subscribe(
                &handle,
                &identity,
                &account_id,
                &*room_key,
                &relay_url,
                &entitlement,
                listener,
                &self.credential_policy(),
                RoomTimings::default(),
            )
            .map_err(room_failure)?;
            let sub = Arc::new(sub);
            let mut t = self.inner.tables();
            if t.shutdown {
                drop(t);
                sub.stop();
                return Err(shut_down());
            }
            if t.rooms.len() >= MAX_OPEN_ACCOUNT_ROOMS {
                drop(t);
                sub.stop();
                return Err(PenServiceError::new(
                    codes::ACCOUNT_ROOM,
                    "account room: too many open rooms",
                ));
            }
            t.rooms.insert(room_id.clone(), sub);
            Ok(room_id)
        })
    }

    /// Apply a network or lifecycle state (wifi, cellular, offline, background, foreground) to a room.
    pub fn update_account_room_network_state(
        &self,
        room_id: String,
        state: String,
    ) -> Result<(), PenServiceError> {
        self.guarded(|| {
            if !matches!(
                state.as_str(),
                "wifi" | "cellular" | "offline" | "background" | "foreground"
            ) {
                return Err(invalid("network state"));
            }
            self.room(&room_id)?
                .update_network_state(&state)
                .map_err(room_failure)
        })
    }

    /// Stop a room (idempotent): no event after this returns except its final "stopped" state.
    pub fn stop_account_room(&self, room_id: String) {
        let _ = self.guarded(|| {
            let room = self.inner.tables().rooms.remove(&room_id);
            if let Some(room) = room {
                room.stop();
            }
            Ok(())
        });
    }

    /// Register or refresh this phone's push device (PUT `/v1/push/devices/{deviceId}`).
    // discipline-allow: suppression-reason the registration takes the Go bridge's registerPushDevice arguments
    #[allow(clippy::too_many_arguments)]
    pub fn register_push_device(
        &self,
        noise_key_b64: String,
        base_url: String,
        account_id: String,
        device_id: String,
        platform: String,
        push_token: String,
        environment: String,
        entitlement: String,
        timeout_ms: u64,
    ) -> Result<PenPushRegistered, PenServiceError> {
        let noise_key_b64 = Zeroizing::new(noise_key_b64);
        let (push_token, entitlement) = (Zeroizing::new(push_token), Zeroizing::new(entitlement));
        self.guarded(|| {
            let identity = identity_from_key(&noise_key_b64)?;
            let timeout = timeout_of(timeout_ms)?;
            let policy = self.credential_policy();
            let r = self.block(async {
                register_push_device(
                    &identity,
                    &base_url,
                    &account_id,
                    &device_id,
                    &platform,
                    &push_token,
                    &environment,
                    &entitlement,
                    timeout,
                    &policy,
                )
                .await
                .map_err(push_failure)
            })?;
            Ok(PenPushRegistered {
                device_id: r.device_id,
                status_code: r.status_code,
                registered: r.registered,
                registered_at_ms: r.registered_at_ms,
            })
        })
    }

    /// Remove this phone's push device (DELETE; 200, 204 and 404 succeed).
    pub fn unregister_push_device(
        &self,
        noise_key_b64: String,
        base_url: String,
        account_id: String,
        device_id: String,
        entitlement: String,
        timeout_ms: u64,
    ) -> Result<(), PenServiceError> {
        let noise_key_b64 = Zeroizing::new(noise_key_b64);
        let entitlement = Zeroizing::new(entitlement);
        self.guarded(|| {
            let identity = identity_from_key(&noise_key_b64)?;
            let timeout = timeout_of(timeout_ms)?;
            let policy = self.credential_policy();
            self.block(async {
                unregister_push_device(
                    &identity,
                    &base_url,
                    &account_id,
                    &device_id,
                    &entitlement,
                    timeout,
                    &policy,
                )
                .await
                .map_err(push_failure)
            })
        })
    }

    /// Close admission, wake every in-flight call, release every stream and room and stop the runtime (idempotent).
    /// Every later call fails `ERR_PEN_RS_SHUT_DOWN`.
    pub fn shutdown(&self) {
        let _ = guard(None, || {
            self.close_all();
            Ok(())
        });
    }
}

#[cfg(test)]
mod bounds_tests {
    use super::*;

    struct NoopRoomEvents;
    impl PenAccountRoomEvents for NoopRoomEvents {
        fn on_presence(&self, _: String, _: String) {}
        fn on_state(&self, _: String, _: String) {}
        fn on_error(&self, _: String, _: String) {}
    }

    #[test]
    fn account_room_table_enforces_max_open_rooms_cap() {
        let mut cfg = default_pen_pairing_config();
        cfg.allow_loopback = true;
        cfg.enforce_relay_allowlist = false;
        let svc = PenPairingService::new(cfg);
        let id = pen_pairing_new_identity().expect("id");
        let noise_key = id.noise_key_b64.expect("noise key");
        let room_key = encode_b64url(&[7u8; 32]);
        let sink: Arc<dyn PenAccountRoomEvents> = Arc::new(NoopRoomEvents);

        let mut rooms = Vec::new();
        for i in 0..MAX_OPEN_ACCOUNT_ROOMS {
            let rid = svc
                .subscribe_account_room(
                    noise_key.clone(),
                    format!("acct-{i}"),
                    room_key.clone(),
                    "http://127.0.0.1:9".into(),
                    String::new(),
                    Arc::clone(&sink),
                )
                .unwrap_or_else(|e| panic!("room #{i} should subscribe within cap: {e:?}"));
            rooms.push(rid);
        }
        let err = svc
            .subscribe_account_room(
                noise_key,
                "acct-overflow".into(),
                room_key,
                "http://127.0.0.1:9".into(),
                String::new(),
                sink,
            )
            .unwrap_err();
        assert_eq!(err.code(), codes::ACCOUNT_ROOM);
        for rid in rooms {
            svc.stop_account_room(rid);
        }
        svc.shutdown();
    }
}
