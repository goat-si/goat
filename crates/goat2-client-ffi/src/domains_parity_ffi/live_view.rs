//! Thin UniFFI handle for `goat2_client_core::domains::live_view::LiveViewStore`.

use std::panic::AssertUnwindSafe;
use std::sync::{Arc, Mutex};

use goat2_client_core::domains::live_view::LiveViewStore;
use serde_json::Value;

pub use super::live_view_input::{
    FfiLiveViewInputAction, FfiLiveViewPointerButton, FfiValidatedLiveViewInput,
};
pub use super::live_view_types::{
    FfiControlLease, FfiControlLeaseHolder, FfiLiveViewAccessMode, FfiLiveViewChange,
    FfiLiveViewChangeBatch, FfiLiveViewFrameTelemetryInput, FfiLiveViewSession,
    FfiLiveViewSessionStatus, FfiLiveViewTargetKind, FfiLiveViewTelemetry, FfiPrivacyCurtainReason,
    FfiPrivacyCurtainState,
};
use super::wake::{FfiParityDomain, FfiParityStoreError, ParityChangeListener, ParityStoreCell};
use crate::pen_transport_ffi::device_stream_binary::{
    IOS_SIM_TAG_INPUT_ADMITTED, IOS_SIM_TAG_SCREEN_CONFIG, decode_device_stream_frame,
    encode_device_stream_input_json, normalize_device_stream_ws_path,
};
use crate::pen_transport_ffi::{
    FfiDeviceStreamBinaryFrame, FfiDeviceStreamInput, PenCloseEvent, PenListenerError,
    PenOpenOptions, PenPathKind, PenSocketListener, PenTransportManager, is_device_stream_route,
};
use crate::rpc_ffi::FfiRpcRequestSpec;

/// Thread-safe UniFFI facade over [`LiveViewStore`] with lock-safe wake signaling.
#[derive(uniffi::Object)]
pub struct LiveViewStoreHandle {
    cell: ParityStoreCell<LiveViewStore>,
}

fn meta(store: &LiveViewStore) -> (u64, u64) {
    (store.revision(), store.pending_changes())
}

#[uniffi::export]
impl LiveViewStoreHandle {
    #[uniffi::constructor]
    pub fn new(environment_id: String) -> Arc<Self> {
        Arc::new(Self {
            cell: ParityStoreCell::new(
                FfiParityDomain::LiveView,
                LiveViewStore::new(environment_id),
            ),
        })
    }

    pub fn open_session(
        &self,
        session_id: String,
        target_kind: FfiLiveViewTargetKind,
        target_id: String,
        access_mode: FfiLiveViewAccessMode,
    ) -> Result<FfiLiveViewSession, FfiParityStoreError> {
        self.cell
            .mutate(
                |store| {
                    store.open_session(
                        session_id,
                        target_kind.into(),
                        target_id,
                        access_mode.into(),
                    )
                },
                meta,
            )?
            .map(Into::into)
            .map_err(Into::into)
    }

    pub fn session(
        &self,
        session_id: String,
    ) -> Result<Option<FfiLiveViewSession>, FfiParityStoreError> {
        self.cell
            .read(|store| store.session(&session_id).cloned().map(Into::into))
    }

    pub fn sessions(&self) -> Result<Vec<FfiLiveViewSession>, FfiParityStoreError> {
        self.cell
            .read(|store| store.sessions().into_iter().map(Into::into).collect())
    }

    pub fn set_session_status(
        &self,
        session_id: String,
        status: FfiLiveViewSessionStatus,
    ) -> Result<(), FfiParityStoreError> {
        self.cell
            .mutate(
                |store| store.set_session_status(&session_id, status.into()),
                meta,
            )?
            .map_err(Into::into)
    }

    pub fn set_access_mode(
        &self,
        session_id: String,
        mode: FfiLiveViewAccessMode,
    ) -> Result<(), FfiParityStoreError> {
        self.cell
            .mutate(
                |store| store.set_access_mode(&session_id, mode.into()),
                meta,
            )?
            .map_err(Into::into)
    }

    pub fn set_privacy_curtain(
        &self,
        session_id: String,
        state: FfiPrivacyCurtainState,
    ) -> Result<(), FfiParityStoreError> {
        self.cell
            .mutate(
                |store| store.set_privacy_curtain(&session_id, state.into()),
                meta,
            )?
            .map_err(Into::into)
    }

    pub fn ingest_frame_telemetry(
        &self,
        session_id: String,
        frame: FfiLiveViewFrameTelemetryInput,
    ) -> Result<FfiLiveViewTelemetry, FfiParityStoreError> {
        self.cell
            .mutate(
                |store| store.ingest_frame_telemetry(&session_id, frame.into()),
                meta,
            )?
            .map(Into::into)
            .map_err(Into::into)
    }

    pub fn apply_control_lease(
        &self,
        session_id: String,
        lease: FfiControlLease,
    ) -> Result<(), FfiParityStoreError> {
        self.cell
            .mutate(
                |store| store.apply_control_lease(&session_id, lease.into()),
                meta,
            )?
            .map_err(Into::into)
    }

    pub fn prepare_input_action(
        &self,
        session_id: String,
        action: FfiLiveViewInputAction,
        now_ms: u64,
    ) -> Result<FfiValidatedLiveViewInput, FfiParityStoreError> {
        self.cell
            .mutate(
                |store| store.prepare_input_action(&session_id, action.into(), now_ms),
                meta,
            )?
            .map(Into::into)
            .map_err(Into::into)
    }

    pub fn close_session(&self, session_id: String) -> Result<bool, FfiParityStoreError> {
        self.cell
            .mutate(|store| store.close_session(&session_id), meta)
    }

    pub fn subscribe(
        &self,
        listener: Arc<dyn ParityChangeListener>,
    ) -> Result<u64, FfiParityStoreError> {
        self.cell.subscribe(listener, meta)
    }

    pub fn unsubscribe(&self, id: u64) -> Result<bool, FfiParityStoreError> {
        self.cell.unsubscribe(id, meta)
    }

    pub fn drain_changes(
        &self,
        byte_budget: u64,
    ) -> Result<FfiLiveViewChangeBatch, FfiParityStoreError> {
        self.cell.drain(byte_budget, |store, budget| {
            store.drain_changes(budget).into()
        })
    }

    pub fn listener_failures(&self) -> u64 {
        self.cell.listener_failures()
    }
}

/// Not called by an app today, so not exported.
impl LiveViewStoreHandle {
    pub fn build_acquire_control_request(
        &self,
        session_id: String,
    ) -> Result<FfiRpcRequestSpec, FfiParityStoreError> {
        self.cell
            .read(|store| store.build_acquire_control_request(&session_id))?
            .map(Into::into)
            .map_err(Into::into)
    }

    pub fn build_release_control_request(
        &self,
        session_id: String,
    ) -> Result<FfiRpcRequestSpec, FfiParityStoreError> {
        self.cell
            .mutate(
                |store| store.build_release_control_request(&session_id),
                meta,
            )?
            .map(Into::into)
            .map_err(Into::into)
    }
}

const MAX_DEVICE_STREAM_CONTROL_JSON_BYTES: usize = 256 * 1024;
const SAFE_DEVICE_STREAM_LISTENER_FAILURE: &str =
    "foreign device stream listener raised an unexpected exception";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum FfiDeviceStreamSessionState {
    Idle,
    Connecting,
    Streaming,
    Paused,
    Closed,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiDeviceStreamSessionConfig {
    pub environment_id: String,
    pub device_id: String,
    pub host_id: String,
    pub platform: String,
    pub access_mode: FfiLiveViewAccessMode,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiDeviceStreamSessionStats {
    pub state: FfiDeviceStreamSessionState,
    pub frames_received: u64,
    pub bytes_received: u64,
    pub invalid_frames_dropped: u64,
    pub inputs_sent: u64,
    pub last_seq: u64,
    pub width: u32,
    pub height: u32,
    pub input_ready: bool,
    pub privacy_curtain: FfiPrivacyCurtainState,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum FfiDeviceStreamListenerError {
    #[error("device stream listener failed: {reason}")]
    Failed { reason: String },
}

impl From<uniffi::UnexpectedUniFFICallbackError> for FfiDeviceStreamListenerError {
    fn from(_error: uniffi::UnexpectedUniFFICallbackError) -> Self {
        Self::Failed {
            reason: SAFE_DEVICE_STREAM_LISTENER_FAILURE.to_owned(),
        }
    }
}

/// Foreign listener implemented by iOS (`+DevicePreview.swift`) and Android
/// (`LiveDevicePreviewSource.kt`) to receive decoded binary frames and control events
/// from a `/ws/device-stream` Pen session with zero locks held during callbacks.
#[uniffi::export(foreign)]
pub trait DeviceStreamListener: Send + Sync {
    fn on_open(&self, path: PenPathKind) -> Result<(), FfiDeviceStreamListenerError>;

    fn on_image_frame(
        &self,
        frame: FfiDeviceStreamBinaryFrame,
    ) -> Result<(), FfiDeviceStreamListenerError>;

    fn on_control_event(&self, event_json: String) -> Result<(), FfiDeviceStreamListenerError>;

    fn on_input_ready(&self, ready: bool) -> Result<(), FfiDeviceStreamListenerError>;

    fn on_close(&self, event: PenCloseEvent) -> Result<(), FfiDeviceStreamListenerError>;
}

struct DeviceStreamSessionInner {
    ws_path: String,
    access_mode: FfiLiveViewAccessMode,
    state: FfiDeviceStreamSessionState,
    active_socket_id: Option<String>,
    last_socket_id: Option<String>,
    active_generation: u64,
    frames_received: u64,
    bytes_received: u64,
    invalid_frames_dropped: u64,
    inputs_sent: u64,
    last_seq: u64,
    width: u32,
    height: u32,
    input_ready: bool,
    privacy_curtain: FfiPrivacyCurtainState,
}

impl DeviceStreamSessionInner {
    fn snapshot_stats(&self) -> FfiDeviceStreamSessionStats {
        FfiDeviceStreamSessionStats {
            state: self.state,
            frames_received: self.frames_received,
            bytes_received: self.bytes_received,
            invalid_frames_dropped: self.invalid_frames_dropped,
            inputs_sent: self.inputs_sent,
            last_seq: self.last_seq,
            width: self.width,
            height: self.height,
            input_ready: self.input_ready,
            privacy_curtain: self.privacy_curtain,
        }
    }

    fn apply_control_json(&mut self, text: &str) -> Result<Option<bool>, FfiParityStoreError> {
        if text.is_empty() || text.len() > MAX_DEVICE_STREAM_CONTROL_JSON_BYTES {
            return Err(FfiParityStoreError::InvalidInput {
                reason: "device stream control JSON exceeds bounds".into(),
            });
        }
        let val: Value =
            serde_json::from_str(text).map_err(|_| FfiParityStoreError::InvalidInput {
                reason: "malformed device stream control JSON".into(),
            })?;
        if let Some(w) = val.get("width").and_then(Value::as_u64)
            && let Some(h) = val.get("height").and_then(Value::as_u64)
            && w > 0
            && h > 0
        {
            self.width = u32::try_from(w).unwrap_or(u32::MAX);
            self.height = u32::try_from(h).unwrap_or(u32::MAX);
        }
        if let Some(engaged) = val.get("privacyCurtain").and_then(Value::as_bool) {
            self.privacy_curtain = if engaged {
                FfiPrivacyCurtainState::Engaged {
                    reason: FfiPrivacyCurtainReason::SecureField,
                }
            } else {
                FfiPrivacyCurtainState::Clear
            };
        } else if let Some(secure) = val.get("secureScreen").and_then(Value::as_bool) {
            self.privacy_curtain = if secure {
                FfiPrivacyCurtainState::Engaged {
                    reason: FfiPrivacyCurtainReason::SecureField,
                }
            } else {
                FfiPrivacyCurtainState::Clear
            };
        }
        let mut ready_update = None;
        if let Some(ready) = val
            .get("inputReady")
            .or_else(|| val.get("inputConnected"))
            .and_then(Value::as_bool)
        {
            self.input_ready = ready;
            ready_update = Some(ready);
        } else if let Some(unavail) = val.get("inputUnavailable").and_then(Value::as_bool) {
            self.input_ready = !unavail;
            ready_update = Some(!unavail);
        }
        Ok(ready_update)
    }

    fn ingest_binary_payload(
        &mut self,
        data: &[u8],
    ) -> Result<DeviceStreamBinaryDispatch, FfiParityStoreError> {
        if data.first() == Some(&IOS_SIM_TAG_SCREEN_CONFIG) && data.len() > 1 {
            let text =
                std::str::from_utf8(&data[1..]).map_err(|_| FfiParityStoreError::InvalidInput {
                    reason: "invalid UTF-8 in serve-sim screen config".into(),
                })?;
            let ready = self.apply_control_json(text)?;
            return Ok(DeviceStreamBinaryDispatch::Control {
                json: text.to_owned(),
                input_ready: ready,
            });
        }
        if data.first() == Some(&IOS_SIM_TAG_INPUT_ADMITTED) {
            self.input_ready = true;
            return Ok(DeviceStreamBinaryDispatch::InputReady(true));
        }
        match decode_device_stream_frame(data) {
            Ok(mut frame) => {
                self.frames_received = self.frames_received.saturating_add(1);
                self.bytes_received = self.bytes_received.saturating_add(data.len() as u64);
                if frame.seq == 0 {
                    self.last_seq = self.last_seq.saturating_add(1);
                    frame.seq = self.last_seq;
                } else {
                    self.last_seq = frame.seq;
                }
                if frame.width > 0 && frame.height > 0 {
                    self.width = frame.width;
                    self.height = frame.height;
                } else if self.width > 0 && self.height > 0 {
                    frame.width = self.width;
                    frame.height = self.height;
                }
                Ok(DeviceStreamBinaryDispatch::Image(frame))
            }
            Err(err) => {
                self.invalid_frames_dropped = self.invalid_frames_dropped.saturating_add(1);
                Err(FfiParityStoreError::InvalidInput {
                    reason: err.to_string(),
                })
            }
        }
    }
}

enum DeviceStreamBinaryDispatch {
    Image(FfiDeviceStreamBinaryFrame),
    Control {
        json: String,
        input_ready: Option<bool>,
    },
    InputReady(bool),
}

struct DeviceStreamSocketAdapter {
    state: Arc<Mutex<DeviceStreamSessionInner>>,
    listener: Arc<dyn DeviceStreamListener>,
}

fn invoke_device_listener(
    f: impl FnOnce() -> Result<(), FfiDeviceStreamListenerError>,
) -> Result<(), PenListenerError> {
    match std::panic::catch_unwind(AssertUnwindSafe(f)) {
        Ok(Ok(())) => Ok(()),
        Ok(Err(err)) => Err(PenListenerError::Failed {
            reason: err.to_string(),
        }),
        Err(_) => Err(PenListenerError::Failed {
            reason: SAFE_DEVICE_STREAM_LISTENER_FAILURE.to_owned(),
        }),
    }
}

impl PenSocketListener for DeviceStreamSocketAdapter {
    fn on_open(
        &self,
        socket_id: String,
        generation: u64,
        path: PenPathKind,
    ) -> Result<(), PenListenerError> {
        let matched = {
            let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if guard.active_socket_id.as_deref() == Some(socket_id.as_str())
                && guard.active_generation == generation
            {
                guard.state = FfiDeviceStreamSessionState::Streaming;
                true
            } else {
                false
            }
        };
        if !matched {
            return Ok(());
        }
        invoke_device_listener(|| self.listener.on_open(path))
    }

    fn on_text_frame(
        &self,
        socket_id: String,
        generation: u64,
        text: String,
    ) -> Result<(), PenListenerError> {
        let ready_update = {
            let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if guard.active_socket_id.as_deref() != Some(socket_id.as_str())
                || guard.active_generation != generation
            {
                return Ok(());
            }
            guard.apply_control_json(&text).ok().flatten()
        };
        if let Some(ready) = ready_update {
            invoke_device_listener(|| self.listener.on_input_ready(ready))?;
        }
        invoke_device_listener(|| self.listener.on_control_event(text))
    }

    fn on_binary_frame(
        &self,
        socket_id: String,
        generation: u64,
        data: Vec<u8>,
    ) -> Result<(), PenListenerError> {
        let dispatch = {
            let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if guard.active_socket_id.as_deref() != Some(socket_id.as_str())
                || guard.active_generation != generation
            {
                return Ok(());
            }
            guard.ingest_binary_payload(&data)
        };
        match dispatch {
            Ok(DeviceStreamBinaryDispatch::Image(frame)) => {
                invoke_device_listener(|| self.listener.on_image_frame(frame))
            }
            Ok(DeviceStreamBinaryDispatch::Control { json, input_ready }) => {
                if let Some(ready) = input_ready {
                    invoke_device_listener(|| self.listener.on_input_ready(ready))?;
                }
                invoke_device_listener(|| self.listener.on_control_event(json))
            }
            Ok(DeviceStreamBinaryDispatch::InputReady(ready)) => {
                invoke_device_listener(|| self.listener.on_input_ready(ready))
            }
            Err(_) => Ok(()),
        }
    }

    fn on_close(&self, event: PenCloseEvent) -> Result<(), PenListenerError> {
        let should_notify = {
            let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let is_current = guard.active_socket_id.as_deref() == Some(event.socket_id.as_str())
                && guard.active_generation == event.generation;
            if is_current {
                guard.active_socket_id = None;
                guard.last_socket_id = None;
                guard.input_ready = false;
                guard.state = if event.clean {
                    FfiDeviceStreamSessionState::Closed
                } else {
                    FfiDeviceStreamSessionState::Error
                };
                true
            } else if guard.active_socket_id.is_none()
                && guard.last_socket_id.as_deref() == Some(event.socket_id.as_str())
                && guard.active_generation == event.generation
            {
                guard.last_socket_id = None;
                true
            } else {
                false
            }
        };
        if !should_notify {
            return Ok(());
        }
        invoke_device_listener(|| self.listener.on_close(event))
    }
}

fn run_device_stream_contained<T>(
    f: impl FnOnce() -> Result<T, FfiParityStoreError>,
) -> Result<T, FfiParityStoreError> {
    std::panic::catch_unwind(AssertUnwindSafe(f)).map_err(|_| FfiParityStoreError::Internal {
        reason: "device stream session operation panicked".into(),
    })?
}

/// Sync-only UniFFI session handle driving binary `/ws/device-stream` image streaming and
/// simulator/emulator tap/swipe/key/button input over [`PenTransportManager`].
#[derive(uniffi::Object)]
pub struct DeviceStreamSessionHandle {
    transport: Option<Arc<PenTransportManager>>,
    inner: Arc<Mutex<DeviceStreamSessionInner>>,
}

impl DeviceStreamSessionHandle {
    fn build(
        transport: Option<Arc<PenTransportManager>>,
        config: FfiDeviceStreamSessionConfig,
    ) -> Result<Arc<Self>, FfiParityStoreError> {
        if config.environment_id.trim().is_empty() || config.environment_id.len() > 256 {
            return Err(FfiParityStoreError::InvalidInput {
                reason: "environment_id must be 1..=256 bytes".into(),
            });
        }
        let ws_path = normalize_device_stream_ws_path(
            Some(&config.device_id),
            Some(&config.host_id),
            Some(&config.platform),
        )
        .map_err(|e| FfiParityStoreError::InvalidInput {
            reason: e.to_string(),
        })?;
        Ok(Arc::new(Self {
            transport,
            inner: Arc::new(Mutex::new(DeviceStreamSessionInner {
                ws_path,
                access_mode: config.access_mode,
                state: FfiDeviceStreamSessionState::Idle,
                active_socket_id: None,
                last_socket_id: None,
                active_generation: 0,
                frames_received: 0,
                bytes_received: 0,
                invalid_frames_dropped: 0,
                inputs_sent: 0,
                last_seq: 0,
                width: 0,
                height: 0,
                input_ready: false,
                privacy_curtain: FfiPrivacyCurtainState::Clear,
            })),
        }))
    }

    fn lock_inner(
        &self,
    ) -> Result<std::sync::MutexGuard<'_, DeviceStreamSessionInner>, FfiParityStoreError> {
        self.inner.lock().map_err(|_| FfiParityStoreError::Poisoned)
    }
}

#[uniffi::export]
impl DeviceStreamSessionHandle {
    #[uniffi::constructor]
    pub fn new(
        transport: Arc<PenTransportManager>,
        config: FfiDeviceStreamSessionConfig,
    ) -> Result<Arc<Self>, FfiParityStoreError> {
        run_device_stream_contained(|| Self::build(Some(transport), config))
    }

    #[uniffi::constructor]
    pub fn new_standalone(
        config: FfiDeviceStreamSessionConfig,
    ) -> Result<Arc<Self>, FfiParityStoreError> {
        run_device_stream_contained(|| Self::build(None, config))
    }

    pub fn ws_path(&self) -> Result<String, FfiParityStoreError> {
        run_device_stream_contained(|| Ok(self.lock_inner()?.ws_path.clone()))
    }

    /// Opens the underlying `/ws/device-stream` Pen WebSocket and attaches `listener`.
    pub fn open(
        &self,
        options: PenOpenOptions,
        listener: Arc<dyn DeviceStreamListener>,
    ) -> Result<(), FfiParityStoreError> {
        run_device_stream_contained(|| {
            let transport =
                self.transport
                    .as_ref()
                    .ok_or_else(|| FfiParityStoreError::InvalidInput {
                        reason: "standalone device stream handle has no PenTransportManager".into(),
                    })?;
            if !is_device_stream_route(&options.ws_path) {
                return Err(FfiParityStoreError::InvalidInput {
                    reason: "ws_path must target /ws/device-stream".into(),
                });
            }
            let socket_id = options.socket_id.clone();
            let generation = options.generation;
            {
                let mut guard = self.lock_inner()?;
                if guard.access_mode == FfiLiveViewAccessMode::Off {
                    return Err(FfiParityStoreError::InvalidInput {
                        reason: "device live access is off".into(),
                    });
                }
                if matches!(
                    guard.state,
                    FfiDeviceStreamSessionState::Connecting
                        | FfiDeviceStreamSessionState::Streaming
                ) {
                    return Err(FfiParityStoreError::InvalidInput {
                        reason: "device stream session is already open".into(),
                    });
                }
                guard.state = FfiDeviceStreamSessionState::Connecting;
                guard.active_socket_id = Some(socket_id.clone());
                guard.last_socket_id = Some(socket_id.clone());
                guard.active_generation = generation;
                guard.input_ready = false;
            }
            let adapter = Arc::new(DeviceStreamSocketAdapter {
                state: Arc::clone(&self.inner),
                listener,
            });
            if let Err(err) = transport.open_socket(options, adapter) {
                let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                if guard.active_socket_id.as_deref() == Some(socket_id.as_str())
                    && guard.active_generation == generation
                {
                    guard.active_socket_id = None;
                    guard.last_socket_id = None;
                    guard.state = FfiDeviceStreamSessionState::Idle;
                }
                return Err(FfiParityStoreError::Internal {
                    reason: err.to_string(),
                });
            }
            Ok(())
        })
    }

    pub fn set_access_mode(&self, mode: FfiLiveViewAccessMode) -> Result<(), FfiParityStoreError> {
        run_device_stream_contained(|| {
            let mut guard = self.lock_inner()?;
            guard.access_mode = mode;
            Ok(())
        })
    }

    pub fn set_privacy_curtain(
        &self,
        curtain: FfiPrivacyCurtainState,
    ) -> Result<(), FfiParityStoreError> {
        run_device_stream_contained(|| {
            let mut guard = self.lock_inner()?;
            guard.privacy_curtain = curtain;
            Ok(())
        })
    }

    /// Validates control permissions + privacy curtain, encodes simulator/emulator input, and
    /// queues it onto the active `/ws/device-stream` socket.
    pub fn send_input(&self, input: FfiDeviceStreamInput) -> Result<(), FfiParityStoreError> {
        run_device_stream_contained(|| {
            let socket_id = {
                let guard = self.lock_inner()?;
                if guard.access_mode != FfiLiveViewAccessMode::Control {
                    return Err(FfiParityStoreError::InvalidInput {
                        reason: "device stream input requires Control access mode".into(),
                    });
                }
                if guard.privacy_curtain != FfiPrivacyCurtainState::Clear {
                    return Err(FfiParityStoreError::InvalidInput {
                        reason: "device stream input blocked while privacy curtain is engaged"
                            .into(),
                    });
                }
                if guard.state != FfiDeviceStreamSessionState::Streaming {
                    return Err(FfiParityStoreError::InvalidInput {
                        reason: "device stream session is not streaming".into(),
                    });
                }
                guard
                    .active_socket_id
                    .clone()
                    .ok_or_else(|| FfiParityStoreError::InvalidInput {
                        reason: "no active device stream socket".into(),
                    })?
            };
            let transport =
                self.transport
                    .as_ref()
                    .ok_or_else(|| FfiParityStoreError::InvalidInput {
                        reason: "standalone device stream handle has no PenTransportManager".into(),
                    })?;
            let _ = encode_device_stream_input_json(&input).map_err(|e| {
                FfiParityStoreError::InvalidInput {
                    reason: e.to_string(),
                }
            })?;
            transport
                .send_device_stream_input(socket_id, input)
                .map_err(|e| FfiParityStoreError::Internal {
                    reason: e.to_string(),
                })?;
            let mut guard = self.lock_inner()?;
            guard.inputs_sent = guard.inputs_sent.saturating_add(1);
            Ok(())
        })
    }

    /// Validates control permissions + privacy curtain and encodes simulator/emulator input to
    /// its canonical JSON wire payload (for standalone/bridge callers).
    pub fn encode_input_json(
        &self,
        input: FfiDeviceStreamInput,
    ) -> Result<String, FfiParityStoreError> {
        run_device_stream_contained(|| {
            {
                let guard = self.lock_inner()?;
                if guard.access_mode != FfiLiveViewAccessMode::Control {
                    return Err(FfiParityStoreError::InvalidInput {
                        reason: "device stream input requires Control access mode".into(),
                    });
                }
                if guard.privacy_curtain != FfiPrivacyCurtainState::Clear {
                    return Err(FfiParityStoreError::InvalidInput {
                        reason: "device stream input blocked while privacy curtain is engaged"
                            .into(),
                    });
                }
            }
            encode_device_stream_input_json(&input).map_err(|e| FfiParityStoreError::InvalidInput {
                reason: e.to_string(),
            })
        })
    }

    /// Decodes one inbound binary frame (`D1` / PNG / JPEG / WebP / serve-sim `0x82`/`0x83`) and
    /// updates telemetry counters. Returns `Some(frame)` for image frames and `None` for control tags.
    pub fn ingest_binary_frame(
        &self,
        data: Vec<u8>,
    ) -> Result<Option<FfiDeviceStreamBinaryFrame>, FfiParityStoreError> {
        run_device_stream_contained(|| {
            let mut guard = self.lock_inner()?;
            match guard.ingest_binary_payload(&data)? {
                DeviceStreamBinaryDispatch::Image(frame) => Ok(Some(frame)),
                DeviceStreamBinaryDispatch::Control { .. }
                | DeviceStreamBinaryDispatch::InputReady(_) => Ok(None),
            }
        })
    }

    /// Applies one inbound JSON control frame (screen dimensions, privacy curtain, input readiness).
    pub fn ingest_text_frame(&self, text: String) -> Result<(), FfiParityStoreError> {
        run_device_stream_contained(|| {
            let mut guard = self.lock_inner()?;
            let _ = guard.apply_control_json(&text)?;
            Ok(())
        })
    }

    /// Cleanly closes the underlying `/ws/device-stream` socket.
    pub fn close(&self, reason: String) -> Result<bool, FfiParityStoreError> {
        run_device_stream_contained(|| {
            let socket_id = {
                let mut guard = self.lock_inner()?;
                guard.state = FfiDeviceStreamSessionState::Closed;
                guard.input_ready = false;
                guard.active_socket_id.take()
            };
            let (Some(transport), Some(sid)) = (&self.transport, socket_id) else {
                return Ok(false);
            };
            transport
                .close_socket(sid, 1000, reason)
                .map_err(|e| FfiParityStoreError::Internal {
                    reason: e.to_string(),
                })
        })
    }

    pub fn stats(&self) -> Result<FfiDeviceStreamSessionStats, FfiParityStoreError> {
        run_device_stream_contained(|| Ok(self.lock_inner()?.snapshot_stats()))
    }
}

#[cfg(test)]
impl DeviceStreamSessionHandle {
    pub(crate) fn attach_test_socket(&self, socket_id: &str) {
        self.attach_test_socket_gen(socket_id, 1);
    }

    pub(crate) fn attach_test_socket_gen(&self, socket_id: &str, generation: u64) {
        let mut guard = self.inner.lock().unwrap();
        guard.active_socket_id = Some(socket_id.to_owned());
        guard.last_socket_id = Some(socket_id.to_owned());
        guard.active_generation = generation;
        guard.state = FfiDeviceStreamSessionState::Streaming;
        guard.input_ready = true;
    }

    pub(crate) fn test_adapter(
        &self,
        listener: Arc<dyn DeviceStreamListener>,
    ) -> Arc<dyn PenSocketListener> {
        Arc::new(DeviceStreamSocketAdapter {
            state: Arc::clone(&self.inner),
            listener,
        })
    }
}

#[cfg(test)]
#[path = "tests_live_view.rs"]
mod tests_device_stream;
