//! Rust-internal `PenSocketListener` bridge eliminating Pen -> Swift/Kotlin -> Rust FFI ping-pong.
//!
//! When a socket is opened via [`super::NativeClientHandle::open_managed_socket`], this bridge
//! receives `on_open`, `on_text_frame`, `on_binary_frame`, and `on_close` directly on the
//! internal `"goat-pen-rs"` Tokio runtime and pipes them straight into `SupervisorHandle`,
//! `HostRpcClientHandle`, `ClientCoreEngine`, `WorkspaceHandle`, `ThreadSessionHandle`, SQLite
//! caches, and `StreamingMarkdownSession` without crossing the FFI boundary.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Weak};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::pen_transport_ffi::{PenCloseEvent, PenListenerError, PenPathKind, PenSocketListener};
use crate::supervisor_ffi::{
    FfiSupervisorCommand, FfiSupervisorEvictionReason, FfiSupervisorFreezeReason,
};

use super::pipeline::MegazordInner;

/// Internal Rust implementation of [`PenSocketListener`] holding a `Weak<MegazordInner>` so
/// dropping [`super::NativeClientHandle`] never leaks a reference cycle.
pub(crate) struct InternalPenSocketBridge {
    inner: Weak<MegazordInner>,
    environment_id: String,
    is_speech: bool,
    attachment_epoch: AtomicU64,
    base_now_ms: u64,
    started_wall_ms: u64,
    last_observed_now_ms: AtomicU64,
}

impl InternalPenSocketBridge {
    #[cfg(test)]
    pub(crate) fn new(
        inner: Weak<MegazordInner>,
        environment_id: String,
        initial_now_ms: u64,
    ) -> Self {
        Self::new_with_speech(inner, environment_id, initial_now_ms, false)
    }

    pub(crate) fn new_with_speech(
        inner: Weak<MegazordInner>,
        environment_id: String,
        initial_now_ms: u64,
        is_speech: bool,
    ) -> Self {
        Self::with_wall_clock(
            inner,
            environment_id,
            initial_now_ms,
            Self::system_now_ms(),
            is_speech,
        )
    }

    fn with_wall_clock(
        inner: Weak<MegazordInner>,
        environment_id: String,
        initial_now_ms: u64,
        started_wall_ms: u64,
        is_speech: bool,
    ) -> Self {
        Self {
            inner,
            environment_id,
            is_speech,
            attachment_epoch: AtomicU64::new(0),
            base_now_ms: initial_now_ms,
            started_wall_ms,
            last_observed_now_ms: AtomicU64::new(initial_now_ms),
        }
    }

    fn system_now_ms() -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .ok()
            .and_then(|d| u64::try_from(d.as_millis()).ok())
            .unwrap_or(0)
    }

    /// Wall-clock timestamp monotonically clamped via `fetch_max` + `last_observed_now_ms` so
    /// timestamps advance across OS sleep (unlike `Instant` which pauses on iOS/macOS sleep) while
    /// never regressing on backward NTP adjustments.
    fn current_ts_ms(&self) -> u64 {
        self.current_ts_ms_at(Self::system_now_ms())
    }

    fn current_ts_ms_at(&self, wall_now_ms: u64) -> u64 {
        let elapsed = wall_now_ms.saturating_sub(self.started_wall_ms);
        let candidate = self.base_now_ms.saturating_add(elapsed);
        let prev = self
            .last_observed_now_ms
            .fetch_max(candidate, Ordering::Relaxed);
        candidate.max(prev)
    }
}

static NEXT_ZSTD_OFFER_SEQ: AtomicU64 = AtomicU64::new(1);

impl PenSocketListener for InternalPenSocketBridge {
    fn on_open(
        &self,
        socket_id: String,
        generation: u64,
        _path: PenPathKind,
    ) -> Result<(), PenListenerError> {
        let Some(inner) = self.inner.upgrade() else {
            return Ok(());
        };
        // Offer `client_ws.zstd/1` (+ pinned dict) BEFORE `attach_socket_internal` publishes
        // `SocketStateChanged { connected: true }` so `transport_negotiate` is deterministically
        // frame #0 in `slot.outbound` even when `wake_armed == false` and a concurrent
        // `drain_changes` immediately enqueues `subscribe_cards`.
        // Use a bounded `req_id` (`<= 48` bytes) so valid 128-byte `socket_id`s never trip
        // `record_zstd_offer`'s 128-byte `req_id` cap.
        if !self.is_speech {
            let seq = NEXT_ZSTD_OFFER_SEQ.fetch_add(1, Ordering::Relaxed);
            let req_id = format!("zstd-{generation}-{seq}");
            let _ = inner.pen.offer_zstd_for_socket(&socket_id, req_id, false);
        }
        let now_ms = self.current_ts_ms();
        match inner.attach_socket_internal(&self.environment_id, &socket_id, now_ms) {
            Ok(outcome) => {
                self.attachment_epoch
                    .store(outcome.attachment_epoch, Ordering::SeqCst);
                Ok(())
            }
            Err(_) => Err(PenListenerError::Failed {
                reason: "internal megazord socket attach failed".into(),
            }),
        }
    }

    fn on_text_frame(
        &self,
        socket_id: String,
        _generation: u64,
        text: String,
    ) -> Result<(), PenListenerError> {
        let Some(inner) = self.inner.upgrade() else {
            return Ok(());
        };
        let epoch = self.attachment_epoch.load(Ordering::SeqCst);
        let now_ms = self.current_ts_ms();
        let _ =
            inner.ingest_raw_frame_internal(&self.environment_id, &socket_id, epoch, text, now_ms);
        Ok(())
    }

    fn on_binary_frame(
        &self,
        socket_id: String,
        _generation: u64,
        data: Vec<u8>,
    ) -> Result<(), PenListenerError> {
        let Some(inner) = self.inner.upgrade() else {
            return Ok(());
        };
        // Decode UTF-8 JSON payloads sent over binary frames without bouncing through foreign code.
        if let Ok(text) = String::from_utf8(data) {
            let epoch = self.attachment_epoch.load(Ordering::SeqCst);
            let now_ms = self.current_ts_ms();
            let _ = inner.ingest_raw_frame_internal(
                &self.environment_id,
                &socket_id,
                epoch,
                text,
                now_ms,
            );
        }
        Ok(())
    }

    fn on_close(&self, event: PenCloseEvent) -> Result<(), PenListenerError> {
        let Some(inner) = self.inner.upgrade() else {
            return Ok(());
        };
        let epoch = self.attachment_epoch.load(Ordering::SeqCst);
        let now_ms = self.current_ts_ms();
        let _ = inner.on_socket_closed_internal(
            &self.environment_id,
            &event.socket_id,
            epoch,
            Some(event.code),
            event.reason,
            now_ms,
        );
        Ok(())
    }
}

fn execute_close_socket_command(
    inner: &MegazordInner,
    environment_id: &str,
    socket_id: &str,
    reason: &crate::supervisor_ffi::FfiSupervisorEvictionReason,
    now_ms: u64,
) {
    let reason_text = format!("{reason:?}");
    let attached_epoch = inner
        .rpc
        .snapshot()
        .ok()
        .and_then(|snap| {
            snap.attached_sockets
                .into_iter()
                .find(|s| s.environment_id == environment_id && s.socket_id == socket_id)
                .map(|s| s.attachment_epoch)
        })
        .unwrap_or(0);
    let _ = inner
        .pen
        .close_socket(socket_id.to_owned(), 1000, reason_text.clone());
    // Tear down synchronously once with the exact attachment_epoch; if Pen later fires
    // `on_close` for the same epoch, `on_socket_closed_internal` detects `!was_active`
    // and skips duplicate `SocketStateChanged` emission.
    let _ = inner.on_socket_closed_internal(
        environment_id,
        socket_id,
        attached_epoch,
        Some(1000),
        reason_text,
        now_ms,
    );
}

/// True for stale background close/freeze directives that must be discarded whenever a newer
/// lifecycle transition has already superseded the quiesce epoch.
///
/// Mirrors `ConnectionGovernor`'s `is_stale_background_command`: preserves non-background freeze
/// reasons (`HiddenTab`, `BackgroundSurface`) so a hidden tab or background surface never loses
/// its freeze directive across a rapid quiesce/resume cycle.
pub(crate) fn is_stale_quiesce_command(cmd: &FfiSupervisorCommand) -> bool {
    matches!(
        cmd,
        FfiSupervisorCommand::CloseSocket {
            reason: FfiSupervisorEvictionReason::Background,
            ..
        } | FfiSupervisorCommand::FreezeSubscriptions {
            reason: FfiSupervisorFreezeReason::AppBackground
                | FfiSupervisorFreezeReason::AppResigning,
        }
    )
}

/// During background quiesce: pump and execute all `CloseSocket` directives immediately on Pen
/// while the lifecycle `epoch` remains current. If a newer lifecycle transition (such as a
/// re-entrant `resume_writes`) advances `lifecycle_epoch` before or during command drain, discard
/// stale `CloseSocket { reason: Background }` and `FreezeSubscriptions` commands while deferring
/// all remaining non-stale commands for `pump_supervisor_commands`.
pub(crate) fn pump_quiesce_close_commands_internal(
    inner: &MegazordInner,
    epoch: u64,
    now_ms: u64,
) -> Result<(), super::types::FfiNativeClientError> {
    if inner
        .lifecycle_epoch
        .load(std::sync::atomic::Ordering::SeqCst)
        != epoch
    {
        return Ok(());
    }
    let commands = inner.supervisor.take_commands().map_err(|e| {
        super::types::FfiNativeClientError::SubsystemFailed {
            subsystem: "supervisor".into(),
            reason: e.to_string(),
        }
    })?;
    for cmd in commands {
        let epoch_current = inner
            .lifecycle_epoch
            .load(std::sync::atomic::Ordering::SeqCst)
            == epoch;
        if !epoch_current {
            if !is_stale_quiesce_command(&cmd)
                && let Ok(mut guard) = inner.lock_runtime()
            {
                guard.push_deferred_supervisor_command(cmd);
            }
            continue;
        }
        match cmd {
            FfiSupervisorCommand::CloseSocket {
                environment_id,
                socket_id,
                reason,
            } => {
                execute_close_socket_command(inner, &environment_id, &socket_id, &reason, now_ms);
            }
            FfiSupervisorCommand::FreezeSubscriptions { .. }
            | FfiSupervisorCommand::UnfreezeSubscriptions => {
                if is_stale_quiesce_command(&cmd) {
                    // Serialize under `self.lifecycle` -> `self.runtime` checked against `epoch`
                    // so a racing `resume_writes_internal` purge can NEVER be followed by a late
                    // stale `FreezeSubscriptions { AppBackground | AppResigning }` push.
                    let _ = inner.apply_if_epoch_current(epoch, false, || {
                        let mut guard = inner.lock_runtime()?;
                        guard.push_deferred_supervisor_command(cmd);
                        Ok(())
                    });
                } else if let Ok(mut guard) = inner.lock_runtime() {
                    guard.push_deferred_supervisor_command(cmd);
                }
            }
            FfiSupervisorCommand::DialSocket { .. }
            | FfiSupervisorCommand::SendKeepalivePing { .. }
            | FfiSupervisorCommand::ProbeSocket { .. } => {}
        }
    }
    Ok(())
}

/// Drain pending [`FfiSupervisorCommand`]s inside Rust and execute transport close/teardown
/// directives directly on [`crate::PenTransportManager`], returning remaining declarative commands
/// (e.g. `DialSocket` / `SendKeepalivePing`) that need host transport parameters.
pub(crate) fn pump_supervisor_commands_internal(
    inner: &Arc<MegazordInner>,
    now_ms: u64,
) -> Result<Vec<FfiSupervisorCommand>, super::types::FfiNativeClientError> {
    let mut deferred = {
        let mut guard = inner.lock_runtime()?;
        std::mem::take(&mut guard.deferred_supervisor_commands)
            .into_iter()
            .collect::<Vec<_>>()
    };
    let commands = inner.supervisor.take_commands().map_err(|e| {
        super::types::FfiNativeClientError::SubsystemFailed {
            subsystem: "supervisor".into(),
            reason: e.to_string(),
        }
    })?;
    deferred.extend(commands);
    let mut unhandled = Vec::new();
    for cmd in deferred {
        match &cmd {
            FfiSupervisorCommand::CloseSocket {
                environment_id,
                socket_id,
                reason,
            } => {
                execute_close_socket_command(inner, environment_id, socket_id, reason, now_ms);
            }
            _ => unhandled.push(cmd),
        }
    }
    Ok(unhandled)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native_client_ffi::types::default_native_client_config;

    #[test]
    fn pen_bridge_routes_open_text_close_with_zero_ffi_calls() {
        let dir = tempfile::tempdir().expect("tempdir");
        let conv_path = dir.path().join("conversations.sqlite");
        let inner = MegazordInner::new(default_native_client_config(
            conv_path.to_string_lossy().into_owned(),
        ))
        .expect("inner");
        let bridge = InternalPenSocketBridge::new(Arc::downgrade(&inner), "env-pen".into(), 10_000);

        bridge
            .on_open("sock-pen-1".into(), 1, PenPathKind::Direct)
            .expect("on_open");
        let epoch = bridge.attachment_epoch.load(Ordering::SeqCst);
        assert!(epoch >= 1);

        let frame = serde_json::json!({
            "type": "text_append",
            "threadId": "thr-pen",
            "itemId": "item-pen",
            "offset": 0,
            "text": "zero ping pong",
            "isFinal": true
        })
        .to_string();
        bridge
            .on_text_frame("sock-pen-1".into(), 1, frame)
            .expect("on_text_frame");

        let metrics = inner.metrics.snapshot();
        assert_eq!(metrics.rust_internal_events_total, 1);
        assert_eq!(
            metrics.ffi_calls_total, 0,
            "Pen-internal ingress must incur ZERO FFI boundary calls"
        );

        bridge
            .on_close(PenCloseEvent {
                socket_id: "sock-pen-1".into(),
                generation: 1,
                code: 1000,
                reason: "done".into(),
                clean: true,
                refusal_reason: None,
                error: None,
            })
            .expect("on_close");

        // Second duplicate close on the same epoch is idempotent and does not emit duplicate event.
        bridge
            .on_close(PenCloseEvent {
                socket_id: "sock-pen-1".into(),
                generation: 1,
                code: 1000,
                reason: "duplicate".into(),
                clean: true,
                refusal_reason: None,
                error: None,
            })
            .expect("duplicate on_close");

        let batch = inner.drain_changes_internal(0).expect("drain");
        let close_events = batch
            .changes
            .iter()
            .filter(|c| {
                matches!(
                    c,
                    super::super::types::FfiNativeClientChange::SocketStateChanged {
                        connected: false,
                        ..
                    }
                )
            })
            .count();
        assert_eq!(close_events, 1, "duplicate close must be deduplicated");
    }

    #[test]
    fn r_p1_10_pump_quiesce_discards_stale_background_close_and_freeze_when_epoch_changes() {
        use crate::supervisor_ffi::{
            FfiSupervisorConnectionKind, FfiSupervisorDrainState, FfiSupervisorEvictionReason,
            FfiSupervisorHostInput, FfiSupervisorHostRole, FfiSupervisorLifecyclePhase,
            FfiSupervisorPeerReachability, FfiSupervisorRoutePreference,
        };

        struct BumpEpochOnWake {
            inner: Weak<MegazordInner>,
        }
        impl super::super::types::NativeClientWakeListener for BumpEpochOnWake {
            fn on_native_changes_available(
                &self,
                _signal: super::super::types::FfiNativeWakeSignal,
            ) -> Result<(), super::super::types::FfiNativeListenerError> {
                if let Some(inner) = self.inner.upgrade() {
                    inner.lifecycle_epoch.fetch_add(1, Ordering::SeqCst);
                }
                Ok(())
            }
        }

        let dir = tempfile::tempdir().expect("tempdir");
        let conv_path = dir.path().join("quiesce_race.sqlite");
        let inner = MegazordInner::new(default_native_client_config(
            conv_path.to_string_lossy().into_owned(),
        ))
        .expect("inner");

        let make_host = |id: &str| FfiSupervisorHostInput {
            environment_id: id.into(),
            display_name: format!("Host {id}"),
            role: FfiSupervisorHostRole::Linked,
            connection_kind: FfiSupervisorConnectionKind::Pen,
            is_hub: id == "env-trigger",
            enabled: true,
            reachability: FfiSupervisorPeerReachability::Reachable,
            server_version: Some("0.2.0".into()),
            drain_state: FfiSupervisorDrainState::Active,
            route_preference: FfiSupervisorRoutePreference::Auto,
            direct_addresses: vec![],
            last_seen_ms: Some(1_000),
        };
        let _ = inner
            .supervisor
            .upsert_host(make_host("env-trigger"))
            .expect("upsert trigger");
        let _ = inner
            .supervisor
            .upsert_host(make_host("env-qrace"))
            .expect("upsert qrace");
        inner
            .supervisor
            .set_home_host(Some("env-trigger".into()))
            .expect("home");

        let trig_ids = inner
            .supervisor
            .request_connect("env-trigger".into(), vec![], 1_000)
            .expect("dial trigger");
        let _ = inner
            .supervisor
            .on_socket_connected("env-trigger".into(), trig_ids[0].clone(), Some(10), 1_050)
            .expect("conn trigger");
        let _ = inner
            .supervisor
            .request_connect("env-qrace".into(), vec![], 1_100)
            .expect("dial qrace");
        let _ = inner.supervisor.take_commands().expect("clear setup dials");

        let _sub = inner
            .subscribe_wake_internal(Arc::new(BumpEpochOnWake {
                inner: Arc::downgrade(&inner),
            }))
            .expect("subscribe wake");

        // 1. First command: CloseSocket(Replaced, env-trigger) runs while epoch_current == true,
        //    fires deliver_wake -> bumps lifecycle_epoch mid-loop.
        inner
            .supervisor
            .request_disconnect("env-trigger".into())
            .expect("disc trigger");
        // 2. Subsequent commands: FreezeSubscriptions(AppBackground) + CloseSocket(Background)
        //    observe `!epoch_current` and MUST be discarded, NOT deferred.
        inner
            .supervisor
            .set_lifecycle_phase(FfiSupervisorLifecyclePhase::Background, 2_000)
            .expect("bg");

        let epoch = inner.lifecycle_epoch.load(Ordering::SeqCst);
        pump_quiesce_close_commands_internal(&inner, epoch, 2_000).expect("pump quiesce");
        assert_ne!(
            inner.lifecycle_epoch.load(Ordering::SeqCst),
            epoch,
            "wake callback must have bumped lifecycle_epoch mid-loop"
        );

        let deferred = {
            let guard = inner.lock_runtime().expect("runtime");
            guard
                .deferred_supervisor_commands
                .iter()
                .cloned()
                .collect::<Vec<_>>()
        };
        assert!(
            !deferred.iter().any(|c| matches!(
                c,
                FfiSupervisorCommand::CloseSocket {
                    reason: FfiSupervisorEvictionReason::Background,
                    ..
                }
            )),
            "stale Background CloseSocket must be discarded when !epoch_current, not deferred: {deferred:?}"
        );
        assert!(
            !deferred
                .iter()
                .any(|c| matches!(c, FfiSupervisorCommand::FreezeSubscriptions { .. })),
            "stale FreezeSubscriptions must be discarded when !epoch_current, not deferred: {deferred:?}"
        );

        // 3. Non-stale commands (e.g. UnfreezeSubscriptions) MUST still be deferred when `!epoch_current`.
        //    Re-arm wake by draining runtime changes, queue CloseSocket(Replaced) + UnfreezeSubscriptions.
        let _ = inner.drain_changes_internal(0).expect("rearm wake");
        inner
            .supervisor
            .set_lifecycle_phase(FfiSupervisorLifecyclePhase::Active, 3_000)
            .expect("active");
        let _ = inner.supervisor.take_commands().expect("clear active");
        let t2 = inner
            .supervisor
            .request_connect("env-trigger".into(), vec![], 3_100)
            .expect("dial trigger 2");
        let _ = inner
            .supervisor
            .on_socket_connected("env-trigger".into(), t2[0].clone(), Some(10), 3_150)
            .expect("conn trigger 2");
        inner.supervisor.set_tab_visible(false).expect("hide tab");
        let _ = inner.supervisor.take_commands().expect("clear hide");

        // Queue CloseSocket(Replaced) (bumps epoch mid-loop) followed by UnfreezeSubscriptions!
        inner
            .supervisor
            .request_disconnect("env-trigger".into())
            .expect("disc trigger 2");
        inner.supervisor.set_tab_visible(true).expect("show tab");

        let epoch2 = inner.lifecycle_epoch.load(Ordering::SeqCst);
        pump_quiesce_close_commands_internal(&inner, epoch2, 3_200).expect("pump quiesce 2");
        assert_ne!(inner.lifecycle_epoch.load(Ordering::SeqCst), epoch2);

        let deferred2 = {
            let guard = inner.lock_runtime().expect("runtime");
            guard
                .deferred_supervisor_commands
                .iter()
                .cloned()
                .collect::<Vec<_>>()
        };
        assert!(
            deferred2
                .iter()
                .any(|c| matches!(c, FfiSupervisorCommand::UnfreezeSubscriptions)),
            "non-stale UnfreezeSubscriptions must still be deferred when !epoch_current: {deferred2:?}"
        );

        // 4. Non-background FreezeSubscriptions (HiddenTab) MUST also survive `!epoch_current`
        //    so a hidden tab never loses its freeze directive across a quiesce/resume race.
        let _ = inner.drain_changes_internal(0).expect("rearm wake 2");
        {
            let mut guard = inner.lock_runtime().expect("runtime");
            guard.deferred_supervisor_commands.clear();
        }
        let t3 = inner
            .supervisor
            .request_connect("env-trigger".into(), vec![], 4_000)
            .expect("dial trigger 3");
        let _ = inner
            .supervisor
            .on_socket_connected("env-trigger".into(), t3[0].clone(), Some(10), 4_050)
            .expect("conn trigger 3");
        let _ = inner.supervisor.take_commands().expect("clear dial 3");
        inner
            .supervisor
            .request_disconnect("env-trigger".into())
            .expect("disc trigger 3");
        inner.supervisor.set_tab_visible(false).expect("hide tab 2");

        let epoch3 = inner.lifecycle_epoch.load(Ordering::SeqCst);
        pump_quiesce_close_commands_internal(&inner, epoch3, 4_100).expect("pump quiesce 3");
        assert_ne!(inner.lifecycle_epoch.load(Ordering::SeqCst), epoch3);

        let deferred3 = {
            let guard = inner.lock_runtime().expect("runtime");
            guard
                .deferred_supervisor_commands
                .iter()
                .cloned()
                .collect::<Vec<_>>()
        };
        assert!(
            deferred3.iter().any(|c| matches!(
                c,
                FfiSupervisorCommand::FreezeSubscriptions {
                    reason: FfiSupervisorFreezeReason::HiddenTab
                }
            )),
            "HiddenTab FreezeSubscriptions must be preserved when !epoch_current: {deferred3:?}"
        );
    }

    #[test]
    fn r_p1_11_bridge_wall_clock_advances_across_sleep_and_clamps_ntp_backward_jumps() {
        let dir = tempfile::tempdir().expect("tempdir");
        let conv_path = dir.path().join("clock_drift.sqlite");
        let inner = MegazordInner::new(default_native_client_config(
            conv_path.to_string_lossy().into_owned(),
        ))
        .expect("inner");

        let start_wall = 1_797_770_000_000u64;
        let bridge = InternalPenSocketBridge::with_wall_clock(
            Arc::downgrade(&inner),
            "env-clock".into(),
            start_wall,
            start_wall,
            false,
        );

        // Initial timestamp matches start_wall.
        assert_eq!(bridge.current_ts_ms_at(start_wall), start_wall);

        // OS sleep of 10 minutes: wall clock jumps +600_000ms -> bridge timestamp advances +600_000ms.
        let after_sleep = start_wall + 600_000;
        assert_eq!(bridge.current_ts_ms_at(after_sleep), after_sleep);

        // NTP backward clock jump (-300_000ms or even < start_wall): strictly monotonic via fetch_max!
        assert_eq!(bridge.current_ts_ms_at(after_sleep - 300_000), after_sleep);
        assert_eq!(bridge.current_ts_ms_at(start_wall - 10_000), after_sleep);

        // Subsequent forward wall-clock tick advances normally past the high-water mark.
        assert_eq!(
            bridge.current_ts_ms_at(after_sleep + 5_000),
            after_sleep + 5_000
        );
    }

    #[test]
    fn internal_pen_bridge_on_open_auto_negotiates_zstd_on_non_speech_and_skips_speech() {
        let dir = tempfile::tempdir().expect("tempdir");
        let conv_path = dir.path().join("zstd_on_open.sqlite");
        let inner = MegazordInner::new(default_native_client_config(
            conv_path.to_string_lossy().into_owned(),
        ))
        .expect("inner");

        // Register a wake listener that immediately queues a `subscribe_cards` frame on Pen when
        // `SocketStateChanged { connected: true }` arrives — proving `transport_negotiate` is
        // deterministically frame #0 BEFORE any wake-triggered subscription RPC.
        struct SendSubOnWake {
            inner: Weak<MegazordInner>,
        }
        impl super::super::types::NativeClientWakeListener for SendSubOnWake {
            fn on_native_changes_available(
                &self,
                _signal: super::super::types::FfiNativeWakeSignal,
            ) -> Result<(), super::super::types::FfiNativeListenerError> {
                if let Some(inner) = self.inner.upgrade() {
                    let batch = inner.drain_changes_internal(0).expect("drain");
                    for change in batch.changes {
                        if let super::super::types::FfiNativeClientChange::SocketStateChanged {
                            socket_id,
                            connected: true,
                            ..
                        } = change
                        {
                            let _ = inner.pen.send_text(
                                socket_id,
                                r#"{"type":"subscribe_cards","subId":"sub-1"}"#.into(),
                            );
                        }
                    }
                }
                Ok(())
            }
        }
        let _sub = inner
            .subscribe_wake_internal(Arc::new(SendSubOnWake {
                inner: Arc::downgrade(&inner),
            }))
            .expect("subscribe wake");

        // 1. Non-speech machine socket MUST auto-negotiate `client_ws.zstd/1` (+ pinned dict) as
        //    frame #0, strictly preceding the wake-triggered `subscribe_cards` frame!
        inner.pen.insert_test_active_slot("sock-machine", false);
        let bridge =
            InternalPenSocketBridge::new(Arc::downgrade(&inner), "env-machine".into(), 10_000);
        bridge
            .on_open("sock-machine".into(), 7, PenPathKind::Direct)
            .expect("on_open machine");

        let frames = inner.pen.drain_test_outbound_text("sock-machine");
        assert!(
            frames.len() >= 2,
            "expected transport_negotiate followed by subscribe_cards, got {frames:?}"
        );
        let first: serde_json::Value =
            serde_json::from_str(&frames[0]).expect("parse first outbound frame");
        assert_eq!(
            first["type"], "transport_negotiate",
            "frame #0 must be client_ws.zstd/1 transport_negotiate, got {frames:?}"
        );
        let offer: Vec<String> =
            serde_json::from_value(first["offer"].clone()).expect("offer array");
        assert!(
            offer
                .iter()
                .any(|t| t == goat2_contracts::CLIENT_WS_ZSTD_CAP),
            "offer must include client_ws.zstd/1: {offer:?}"
        );
        assert!(
            offer
                .iter()
                .any(|t| t == goat2_contracts::CLIENT_WS_ZSTD_DICT_CAP),
            "offer must include pinned zstd dict token: {offer:?}"
        );
        assert!(
            frames[1].contains("subscribe_cards"),
            "subscribe_cards must follow transport_negotiate: {frames:?}"
        );

        // 2. Speech socket MUST NOT offer `client_ws.zstd/1` (both via `is_speech` flag on
        //    `InternalPenSocketBridge` AND defense-in-depth `slot.is_speech` guard in Pen).
        inner.pen.insert_test_active_slot("sock-speech", true);
        let speech_bridge = InternalPenSocketBridge::new_with_speech(
            Arc::downgrade(&inner),
            "env-speech".into(),
            10_100,
            true,
        );
        speech_bridge
            .on_open("sock-speech".into(), 8, PenPathKind::Direct)
            .expect("on_open speech");
        let speech_frames = inner.pen.drain_test_outbound_text("sock-speech");
        assert!(
            !speech_frames
                .iter()
                .any(|f| f.contains("transport_negotiate")),
            "speech socket must NEVER offer client_ws.zstd/1: {speech_frames:?}"
        );

        // 3. Max-length 128-byte `socket_id` must still negotiate `client_ws.zstd/1` cleanly
        //    (bounded `req_id` never exceeds `record_zstd_offer`'s 128-byte limit).
        let max_len_socket_id = "s".repeat(128);
        inner.pen.insert_test_active_slot(&max_len_socket_id, false);
        let long_bridge =
            InternalPenSocketBridge::new(Arc::downgrade(&inner), "env-long".into(), 10_200);
        long_bridge
            .on_open(max_len_socket_id.clone(), 9, PenPathKind::Relay)
            .expect("on_open 128-byte socket_id");
        let long_frames = inner.pen.drain_test_outbound_text(&max_len_socket_id);
        let long_first: serde_json::Value =
            serde_json::from_str(long_frames.first().expect("zstd offer queued"))
                .expect("parse long offer");
        assert_eq!(long_first["type"], "transport_negotiate");
        let req_id_str = long_first["reqId"].as_str().expect("reqId string");
        assert!(
            !req_id_str.is_empty() && req_id_str.len() <= 128,
            "req_id must stay within 128-byte limit: {req_id_str:?}"
        );
    }
}
