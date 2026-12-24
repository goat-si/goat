//! Listing, attaching, reading, writing and resizing this host's terminals.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use serde_json::{Value, json};
use tokio::sync::oneshot;

use super::super::client::HcError;
use super::super::conpty_dec9001::{
    Dec9001InputSegment, Dec9001Snapshot, partition_dec9001_input_segments,
    split_input_preserving_sequences,
};
use super::super::frame::FrameWriteFate;
use super::super::lease::{
    AcquireTypingLease, LeaseAcquireResult, LeaseReleaseResult, LeaseTakeoverAudit,
    LeaseTakeoverResult, MAX_LEASED_INPUT_BYTES, PaneInput, PaneLeaseState, PrepareWrite,
    ReleaseLease, TakeoverLease, TypingLeaseSnapshot, WriteOutcome,
};
use super::super::osc7501::{EffectiveProgramState, NativeAgentStatus, ProgramStateRecord};
use super::attach::{AttachTask, attach_task};
use super::{
    AttachHandle, Attached, GridChange, LABEL_DATA, LABEL_THREAD, Subscription, TerminalCursor,
    TerminalError, TerminalEvent, TerminalInfo, TerminalRead, TerminalService, Viewer, brain_holds,
    check_address, queue_resize_frame,
};

impl AttachHandle {
    /// Which attach this is (a kept terminal's new shell is a new attach). Cursors take the epoch of
    /// each read instead: a clear starts a new one within the same attach.
    pub fn id(&self) -> u64 {
        self.0.0.id
    }

    /// This attach's buffer from `from` (its retained start when `None` or of another epoch: a reset).
    pub fn read(&self, from: Option<TerminalCursor>, max_bytes: usize) -> TerminalRead {
        self.0.0.read(from, max_bytes)
    }

    pub fn exited(&self) -> Option<Value> {
        self.0.0.exited()
    }

    /// The number of this attach's end, once it ended: above the `seq` of all its output.
    pub fn final_seq(&self) -> Option<u64> {
        let state = self
            .0
            .0
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.exited.as_ref().map(|_| state.last_seq)
    }

    /// The core reported this terminal's new shell (also when that came before this attach ended).
    pub fn restart_seen(&self) -> bool {
        self.0.0.restart_seen.load(Ordering::Acquire)
    }

    /// [`Self::restart_seen`], cleared: each `restarted` from the core is acted on once.
    pub fn take_restart_seen(&self) -> bool {
        self.0.0.restart_seen.swap(false, Ordering::AcqRel)
    }

    /// The terminal's grid as the core last applied it, `at` the end of the buffer now (after a
    /// lagged subscription missed a [`TerminalEvent::Resized`]).
    pub fn grid(&self) -> GridChange {
        self.0
            .0
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .grid_now()
    }

    /// Current typing lease snapshot (for recovery after a lagged subscription).
    pub fn lease(&self) -> TypingLeaseSnapshot {
        let now_ms = self.0.0.lease_clock.now_ms();
        self.0
            .0
            .control
            .lease
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .snapshot(now_ms)
    }

    /// Reports through this many queued events are covered by the snapshot.
    /// Publishers hold the program lock until their change has been broadcast.
    pub fn recover_program_state(
        &self,
        events: &tokio::sync::broadcast::Receiver<TerminalEvent>,
    ) -> (usize, Option<EffectiveProgramState>) {
        let ps = self
            .0
            .0
            .control
            .program_state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        (events.len(), ps.effective_status())
    }

    /// Current effective program state (for recovery after a lagged subscription).
    pub fn program_state(&self) -> Option<EffectiveProgramState> {
        self.0
            .0
            .control
            .program_state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .effective_status()
    }

    /// Current tracked Windows ConPTY DEC `9001` (`win32-input-mode`) state for this attach.
    pub fn dec9001_state(&self) -> Dec9001Snapshot {
        self.0
            .0
            .control
            .dec9001
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .snapshot()
    }
}

impl TerminalService {
    /// This host's terminals for a thread, live and finished.
    pub async fn list(&self, thread_id: &str) -> Result<Vec<TerminalInfo>, TerminalError> {
        let client = self.client().await?;
        let result = client
            .call(
                "terminal.list",
                json!({"all": true, "labels": {LABEL_THREAD: thread_id, LABEL_DATA: &*self.owner.data_label}}),
            )
            .await?;
        // The core filters by labels; check again so a core that does not still never hands out others.
        Ok(result
            .get("terminals")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|r| self.owner.info(r))
            .filter(|t| t.thread_id == thread_id)
            .collect())
    }

    pub(super) fn registered(&self, address: &str) -> Option<Arc<Attached>> {
        self.registry
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .attached
            .get(address)
            .filter(|a| a.ready.load(Ordering::Acquire))
            .cloned()
    }

    /// The attach for a terminal: the live one, else a new one (new epoch). An ended attach is reused
    /// only while the core says the terminal is not live; its buffer stays readable.
    pub(super) async fn attach(
        &self,
        address: &str,
        cols: u16,
        rows: u16,
    ) -> Result<Arc<Attached>, TerminalError> {
        check_address(address)?;
        let client = self.client().await?;
        // Ownership is checked on every subscribe, not only on the first attach.
        let info = match self.owned_record(&client, address).await {
            Ok(info) => Some(info),
            Err(TerminalError::Core(HcError::Rpc { kind, .. })) if kind == "not_found" => None,
            Err(e) => {
                if matches!(e, TerminalError::NotOwned(_)) {
                    self.registry
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .revoke(address);
                }
                return Err(e);
            }
        };
        if let Some(found) = self.registered(address) {
            // The core can close a stream while the terminal lives on (a kept terminal whose program
            // was lost gets a new shell; a remote relay that cannot resume; a lost connection): attach
            // again whenever the core says the terminal is live.
            let live = info.as_ref().is_some_and(|i| i.live);
            if found.exited().is_none() || !live {
                return Ok(found);
            }
        }
        let Some(info) = info else {
            return Err(TerminalError::Core(HcError::Rpc {
                kind: "not_found".into(),
                message: format!("no terminal {address}"),
                hint: None,
            }));
        };
        // The attach runs in its own task so a cancelled caller never strands a core channel.
        let task = tokio::spawn(attach_task(AttachTask {
            client,
            address: address.to_string(),
            thread_id: info.thread_id,
            cwd: info.cwd,
            cols,
            rows,
            owner: self.owner.clone(),
            registry: self.registry.clone(),
            attaching: self.attaching.clone(),
            epoch: self.next_epoch.fetch_add(1, Ordering::Relaxed),
            history_lines: self.config.history_lines,
            history_bytes: self.config.history_bytes,
            suspend_policy: self.suspend_policy.clone(),
            lease_clock: self.lease_clock.clone(),
            lease_epoch_seed: self.lease_epoch_seed,
        }));
        task.await
            .map_err(|e| TerminalError::Core(HcError::Protocol(format!("attach task: {e}"))))?
    }

    /// Attaches if needed, then the buffered output from `from` (the retained start when `None` or when
    /// the cursor belongs to another attach, up to `max_bytes`) and the live events after it, taken
    /// together so nothing is missed or repeated.
    pub async fn subscribe(
        &self,
        address: &str,
        from: Option<TerminalCursor>,
        max_bytes: usize,
        cols: u16,
        rows: u16,
    ) -> Result<Subscription, TerminalError> {
        let attached = self.attach(address, cols, rows).await?;
        let mut state = attached
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        // Counted before the read, so the read's wake does not arm the idle timer.
        let viewer = Viewer::new(attached.clone(), &mut state);
        // Subscribed before the snapshots, so a change between them arrives as an event.
        let (events, program_state) = {
            let ps = attached
                .control
                .program_state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            (attached.events.subscribe(), ps.effective_status())
        };
        let now_ms = self.lease_clock.now_ms();
        let lease = {
            let mut lease = attached
                .control
                .lease
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            broadcast_expiry(&attached, &mut lease, now_ms);
            lease.snapshot(now_ms)
        };
        Ok(Subscription {
            read: attached.read_locked(&mut state, from, max_bytes),
            exited: state.exited.clone(),
            events,
            grid: state.grid_now(),
            lease,
            program_state,
            attach: AttachHandle(Arc::new(viewer)),
        })
    }

    /// The core's record of a terminal this host owns.
    pub async fn record(&self, address: &str) -> Result<TerminalInfo, TerminalError> {
        let client = self.client().await?;
        self.owned_record(&client, address).await
    }

    /// More buffered output from a cursor (after a lagged subscription, or a large replay).
    pub fn read(
        &self,
        address: &str,
        from: Option<TerminalCursor>,
        max_bytes: usize,
    ) -> Result<TerminalRead, TerminalError> {
        let attached = self
            .registered(address)
            .ok_or_else(|| TerminalError::NotAttached(address.to_string()))?;
        Ok(attached.read(from, max_bytes))
    }

    /// Read buffered output for MCP `terminal.read` without resizing an already-attached terminal
    /// (attaches with the terminal's current dimensions only when not yet attached), returning the
    /// read plus the buffer's current end position.
    pub async fn read_for_mcp(
        &self,
        address: &str,
        from: Option<TerminalCursor>,
        max_bytes: usize,
        cols: u16,
        rows: u16,
    ) -> Result<(TerminalRead, u64), TerminalError> {
        let attached = match self.registered(address) {
            Some(attached) => attached,
            None => self.attach(address, cols.max(1), rows.max(1)).await?,
        };
        let mut state = attached
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let end_position = state.history.position();
        Ok((
            attached.read_locked(&mut state, from, max_bytes),
            end_position,
        ))
    }

    /// Send bytes to an agent-owned terminal (attaching at its current dimensions if needed).
    pub async fn write_for_mcp(
        &self,
        address: &str,
        bytes: &[u8],
        cols: u16,
        rows: u16,
    ) -> Result<(), TerminalError> {
        let attached = match self.registered(address) {
            Some(attached) => attached,
            None => self.attach(address, cols.max(1), rows.max(1)).await?,
        };
        if attached.revoked.load(Ordering::Acquire) {
            return Err(TerminalError::NotOwned(address.to_string()));
        }
        if attached.exited().is_some() {
            return Err(TerminalError::Ended(address.to_string()));
        }
        brain_holds()?;
        self.write_unleased(address, &attached, bytes, None).await
    }

    /// v1 `terminal.clear` (Manager.ts:2762-2789 @ 916b5ccc1b2): a terminal this host owns, live or
    /// ended, drops its buffered output, as v1's history.clear() (positions from 0, a new generation:
    /// here a new cursor epoch, so every view and every older cursor reads a reset). Nothing reaches
    /// the program, as in v1. herdr-core keeps its own scrollback: an attach made later (a host
    /// restart, a lost core connection) paints that again.
    pub async fn clear(&self, address: &str) -> Result<(), TerminalError> {
        let client = self.client().await?;
        self.owned_record(&client, address).await?;
        brain_holds()?;
        {
            let mut gens = self
                .generations
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let entry = gens.entry(address.to_owned()).or_insert(0);
            *entry = entry.saturating_add(1);
        }
        if let Some(attached) = self.registered(address) {
            let mut state = attached
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            state.history.clear();
            state.epoch = self.next_epoch.fetch_add(1, Ordering::Relaxed);
            let at = TerminalCursor {
                epoch: state.epoch,
                position: state.history.position(),
            };
            let _ = attached.events.send(TerminalEvent::Cleared { at });
        }
        Ok(())
    }

    pub(super) fn live(&self, address: &str) -> Result<Arc<Attached>, TerminalError> {
        let attached = self
            .registered(address)
            .filter(|a| !a.revoked.load(Ordering::Acquire))
            .ok_or_else(|| TerminalError::NotAttached(address.to_string()))?;
        if attached.exited().is_some() {
            return Err(TerminalError::Ended(address.to_string()));
        }
        Ok(attached)
    }

    fn ensure_no_active_lease(
        &self,
        address: &str,
        attached: &Arc<Attached>,
    ) -> Result<(), TerminalError> {
        if let Some(holder) = live_lease_holder(attached, self.lease_clock.now_ms()) {
            return Err(TerminalError::NotLeaseHolder {
                address: address.to_string(),
                holder: Some(holder),
            });
        }
        Ok(())
    }

    fn no_active_lease_guard(
        &self,
        attached: &Arc<Attached>,
        extra: Option<super::super::client::FrameGuard>,
    ) -> super::super::client::FrameGuard {
        let clock = self.lease_clock.clone();
        let revoked = attached.clone();
        Arc::new(move || {
            if revoked.revoked.load(Ordering::Acquire) {
                return false;
            }
            if let Some(ref inner) = extra
                && !inner()
            {
                return false;
            }
            live_lease_holder(&revoked, clock.now_ms()).is_none()
        })
    }

    /// Unleased input. It holds the pane's write gate until every frame is written, so no lease
    /// change lands in between, and a frame the guard refuses is reported, never taken for written.
    async fn write_unleased(
        &self,
        address: &str,
        attached: &Arc<Attached>,
        bytes: &[u8],
        extra: Option<super::super::client::FrameGuard>,
    ) -> Result<(), TerminalError> {
        let _gate = attached.control.input_order.lock().await;
        self.ensure_no_active_lease(address, attached)?;
        let guard = self.no_active_lease_guard(attached, extra);
        for chunk in split_input_preserving_sequences(bytes, MAX_LEASED_INPUT_BYTES) {
            let deadline = goat2_engine_api::brain_deadline::call_brain_deadline();
            let (sent_tx, sent_rx) = oneshot::channel::<bool>();
            let commit: super::super::client::FrameCommit = Box::new(move || {
                let _ = sent_tx.send(deadline.is_some_and(|d| d.passed()));
            });
            attached
                .client
                .send_frame_guarded_with_commit(
                    attached.channel,
                    super::super::frame::DATA,
                    chunk,
                    Some(guard.clone()),
                    Some(commit),
                )
                .await?;
            match sent_rx.await {
                Ok(false) => {}
                Ok(true) => return Err(HcError::LateWrite.into()),
                Err(_) if deadline.is_some_and(|d| d.passed()) => {
                    return Err(HcError::BrainDeadline.into());
                }
                Err(_) => {
                    self.ensure_no_active_lease(address, attached)?;
                    if deadline.is_some() || attached.client.is_closed() {
                        return Err(HcError::Closed.into());
                    }
                    // Refused for a replaced attach or by the caller's own guard: dropped, as before.
                    return Ok(());
                }
            }
        }
        Ok(())
    }

    /// Keys or pasted text (terminal-encoded bytes) for an attached terminal.
    /// Fails closed with [`TerminalError::NotLeaseHolder`] when a collaborative typing lease is active.
    pub async fn write(&self, address: &str, bytes: &[u8]) -> Result<(), TerminalError> {
        let attached = self.live(address)?;
        self.write_unleased(address, &attached, bytes, None).await
    }

    /// Terminal-generated automatic protocol responses (such as Windows ConPTY DEC `9001` DECRPM
    /// replies `CSI ? 9001 ; Ps $ y`). Serialized on the same per-pane `input_order` lock as user
    /// input so responses never reorder or interleave mid-sequence, uses `frame::AUTOMATIC_INPUT`
    /// when negotiated (falling back to `frame::DATA` on older cores), bypasses only an active
    /// typing lease, and enforces revocation/ownership on every frame.
    pub async fn write_automatic_input(
        &self,
        address: &str,
        bytes: &[u8],
    ) -> Result<(), TerminalError> {
        if bytes.is_empty() {
            return Ok(());
        }
        let attached = self.live(address)?;
        let _gate = attached.control.input_order.lock().await;
        if attached.revoked.load(Ordering::Acquire) {
            return Err(TerminalError::NotOwned(address.to_string()));
        }
        let attached_for_guard = attached.clone();
        let guard: super::super::client::FrameGuard =
            Arc::new(move || !attached_for_guard.revoked.load(Ordering::Acquire));
        let kind = if attached.client.features().automatic_input {
            super::super::frame::AUTOMATIC_INPUT
        } else {
            super::super::frame::DATA
        };
        for chunk in split_input_preserving_sequences(bytes, MAX_LEASED_INPUT_BYTES) {
            let deadline = goat2_engine_api::brain_deadline::call_brain_deadline();
            let (sent_tx, sent_rx) = oneshot::channel::<bool>();
            let commit: super::super::client::FrameCommit = Box::new(move || {
                let _ = sent_tx.send(deadline.is_some_and(|d| d.passed()));
            });
            attached
                .client
                .send_frame_guarded_with_commit(
                    attached.channel,
                    kind,
                    chunk,
                    Some(guard.clone()),
                    Some(commit),
                )
                .await?;
            match sent_rx.await {
                Ok(false) => {}
                Ok(true) => return Err(HcError::LateWrite.into()),
                Err(_) if deadline.is_some_and(|d| d.passed()) => {
                    return Err(HcError::BrainDeadline.into());
                }
                Err(_) => {
                    if attached.revoked.load(Ordering::Acquire) {
                        return Err(TerminalError::NotOwned(address.to_string()));
                    }
                    if deadline.is_some() || attached.client.is_closed() {
                        return Err(HcError::Closed.into());
                    }
                    return Ok(());
                }
            }
        }
        let dec9001_responses = partition_dec9001_input_segments(bytes)
            .into_iter()
            .filter(|seg| matches!(seg, Dec9001InputSegment::AutomaticDec9001Response(_)))
            .count();
        if dec9001_responses > 0 {
            let mut tracker = attached
                .control
                .dec9001
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            for _ in 0..dec9001_responses {
                tracker.record_response_sent();
            }
        }
        Ok(())
    }

    /// Current tracked Windows ConPTY DEC `9001` (`win32-input-mode`) state for an attached pane.
    pub fn dec9001_state(&self, address: &str) -> Result<Dec9001Snapshot, TerminalError> {
        let attached = self
            .registered(address)
            .ok_or_else(|| TerminalError::NotAttached(address.to_string()))?;
        Ok(attached
            .control
            .dec9001
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .snapshot())
    }

    pub async fn write_guarded(
        &self,
        address: &str,
        bytes: &[u8],
        allow: super::super::client::FrameGuard,
    ) -> Result<(), TerminalError> {
        if !allow() {
            return Ok(());
        }
        let attached = self.live(address)?;
        self.write_unleased(address, &attached, bytes, Some(allow))
            .await
    }

    /// Acquires or renews the single-writer typing lease (`H-45`) for an attached live terminal.
    /// Lease changes wait on the pane's write gate, so none lands while a write is in flight.
    pub async fn acquire_typing_lease(
        &self,
        address: &str,
        req: AcquireTypingLease,
    ) -> Result<LeaseAcquireResult, TerminalError> {
        let attached = self.live(address)?;
        let _gate = attached.control.input_order.lock().await;
        let now_ms = self.lease_clock.now_ms();
        let result = attached
            .control
            .lease
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .acquire(req, now_ms);
        if let LeaseAcquireResult::Granted { ref event, .. } = result {
            let _ = attached
                .events
                .send(TerminalEvent::LeaseHolderChanged(event.clone()));
        }
        Ok(result)
    }

    /// Releases the typing lease if `(client_id, lease_epoch, lease_token)` matches the active holder.
    pub async fn release_typing_lease(
        &self,
        address: &str,
        req: ReleaseLease,
    ) -> Result<LeaseReleaseResult, TerminalError> {
        let attached = self.live(address)?;
        let _gate = attached.control.input_order.lock().await;
        let now_ms = self.lease_clock.now_ms();
        let result = attached
            .control
            .lease
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .release(req, now_ms);
        if let LeaseReleaseResult::Released(ref event) = result {
            let _ = attached
                .events
                .send(TerminalEvent::LeaseHolderChanged(event.clone()));
        }
        Ok(result)
    }

    /// Performs an audited takeover of the pane's typing lease, strictly bumping `lease_epoch` and
    /// broadcasting [`TerminalEvent::LeaseHolderChanged`].
    pub async fn takeover_typing_lease(
        &self,
        address: &str,
        req: TakeoverLease,
    ) -> Result<LeaseTakeoverResult, TerminalError> {
        let attached = self.live(address)?;
        let _gate = attached.control.input_order.lock().await;
        let now_ms = self.lease_clock.now_ms();
        let result = attached
            .control
            .lease
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .takeover(req, now_ms);
        if let LeaseTakeoverResult::TakenOver { ref event, .. } = result {
            let _ = attached
                .events
                .send(TerminalEvent::LeaseHolderChanged((**event).clone()));
        }
        Ok(result)
    }

    /// Returns the pane's current typing-lease snapshot (omitting `lease_token`), expiring a stale
    /// lease if its TTL has elapsed.
    pub fn lease_snapshot(&self, address: &str) -> Result<TypingLeaseSnapshot, TerminalError> {
        let attached = self
            .registered(address)
            .ok_or_else(|| TerminalError::NotAttached(address.to_string()))?;
        let now_ms = self.lease_clock.now_ms();
        let mut lease = attached
            .control
            .lease
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        broadcast_expiry(&attached, &mut lease, now_ms);
        Ok(lease.snapshot(now_ms))
    }

    /// Returns the bounded takeover audit trail for an attached terminal.
    pub fn lease_takeover_audits(
        &self,
        address: &str,
    ) -> Result<Vec<LeaseTakeoverAudit>, TerminalError> {
        let attached = self
            .registered(address)
            .ok_or_else(|| TerminalError::NotAttached(address.to_string()))?;
        Ok(attached
            .control
            .lease
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .takeover_audits())
    }

    /// Writes collaborative terminal input gated by `(client_id, lease_epoch, lease_token, input_seq)`.
    ///
    /// Enforces H-45 single-writer lease ownership, strict monotonic sequence contiguity with
    /// idempotent deduplication (`input_seq <= last_acked_seq`), single-frame atomic dispatch, and
    /// writer-side Drop-guarded fate tracking so disconnects or aborts after dispatch start are
    /// recorded as non-retryable [`WriteOutcome::OutcomeUnknown`] even if the caller is cancelled.
    pub async fn write_leased(
        &self,
        address: &str,
        input: PaneInput,
    ) -> Result<WriteOutcome, TerminalError> {
        let attached = self.live(address)?;
        brain_holds()?;
        // Held until the writer settles this frame's fate (moved into `on_fate` below), even when
        // this caller is cancelled: no lease change lands while the frame may still be written.
        let gate = attached.control.input_order.clone().lock_owned().await;

        let now_ms = self.lease_clock.now_ms();
        {
            let mut lease = attached
                .control
                .lease
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            broadcast_expiry(&attached, &mut lease, now_ms);
            if let PrepareWrite::Immediate(outcome) = lease.prepare_write(&input, now_ms) {
                return Ok(outcome);
            }
        }

        let lease_for_guard = attached.control.lease.clone();
        let clock_for_guard = self.lease_clock.clone();
        let attached_for_guard = attached.clone();
        let client_id = input.client_id.clone();
        let lease_epoch = input.lease_epoch;
        let lease_token = input.lease_token.clone();
        let guard: super::super::client::FrameGuard = Arc::new(move || {
            if attached_for_guard.revoked.load(Ordering::Acquire) {
                return false;
            }
            let now_ms = clock_for_guard.now_ms();
            let mut lease = lease_for_guard
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            broadcast_expiry(&attached_for_guard, &mut lease, now_ms);
            lease.is_holder_valid(&client_id, lease_epoch, &lease_token, now_ms)
        });

        let (tx, rx) = oneshot::channel::<(FrameWriteFate, WriteOutcome)>();
        let lease_for_fate = attached.control.lease.clone();
        let clock_for_fate = self.lease_clock.clone();
        let input_seq = input.input_seq;
        let on_fate = move |fate: FrameWriteFate| {
            let now_ms = clock_for_fate.now_ms();
            let outcome = lease_for_fate
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .complete_write(lease_epoch, input_seq, fate, now_ms);
            let _ = tx.send((fate, outcome));
            drop(gate);
        };

        if let Err(err) = attached
            .client
            .send_input_with_fate(attached.channel, &input.bytes, Some(guard), on_fate)
            .await
        {
            return Err(err.into());
        }

        match rx.await {
            Ok((FrameWriteFate::NotWrittenClosed, _)) => Err(TerminalError::Core(HcError::Closed)),
            Ok((FrameWriteFate::NotWrittenBrainDeadline, _)) => {
                Err(TerminalError::Core(HcError::BrainDeadline))
            }
            Ok((_, outcome)) => Ok(outcome),
            Err(_) => {
                // Should never happen because WriteFateGuard always fires in Drop; fail safe as
                // non-retryable OutcomeUnknown if the channel vanished unexpectedly.
                let now_ms = self.lease_clock.now_ms();
                let outcome = attached
                    .control
                    .lease
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .complete_write(
                        lease_epoch,
                        input_seq,
                        FrameWriteFate::OutcomeUnknown,
                        now_ms,
                    );
                Ok(outcome)
            }
        }
    }

    /// Sets or clears explicit native agent self-reported status on an attached terminal.
    /// Active native agent status takes precedence over OSC 7501 until cleared.
    pub fn set_native_agent_status(
        &self,
        address: &str,
        status: Option<NativeAgentStatus>,
    ) -> Result<Option<EffectiveProgramState>, TerminalError> {
        let attached = self
            .registered(address)
            .ok_or_else(|| TerminalError::NotAttached(address.to_string()))?;
        let mut ps = attached
            .control
            .program_state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let changed = ps.set_native_agent_status(status);
        let effective = ps.effective_status();
        if changed {
            let _ = attached.events.send(TerminalEvent::ProgramStateChanged {
                state: effective.clone(),
            });
        }
        Ok(effective)
    }

    /// Returns the current effective program state (native agent status or active OSC 7501 state).
    pub fn effective_program_state(
        &self,
        address: &str,
    ) -> Result<Option<EffectiveProgramState>, TerminalError> {
        let attached = self
            .registered(address)
            .ok_or_else(|| TerminalError::NotAttached(address.to_string()))?;
        Ok(attached
            .control
            .program_state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .effective_status())
    }

    /// Returns the raw OSC 7501 root record (`id: None`) or a keyed child record (`id: Some(...)`).
    pub fn program_state_record(
        &self,
        address: &str,
        id: Option<&str>,
    ) -> Result<Option<ProgramStateRecord>, TerminalError> {
        let attached = self
            .registered(address)
            .ok_or_else(|| TerminalError::NotAttached(address.to_string()))?;
        let ps = attached
            .control
            .program_state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        Ok(match id {
            None => ps.osc_root_record().cloned(),
            Some(key) => ps.get_record(key).cloned(),
        })
    }

    pub async fn resize(&self, address: &str, cols: u16, rows: u16) -> Result<(), TerminalError> {
        let attached = self.live(address)?;
        queue_resize_frame(attached, (cols, rows), None).await
    }

    pub async fn resize_guarded(
        &self,
        address: &str,
        cols: u16,
        rows: u16,
        allow: super::super::client::FrameGuard,
    ) -> Result<(), TerminalError> {
        if !allow() {
            return Ok(());
        }
        let attached = self.live(address)?;
        queue_resize_frame(attached, (cols, rows), Some(allow)).await
    }
}

/// Expires the pane's lease when its TTL ran out and tells every viewer.
fn broadcast_expiry(attached: &Attached, lease: &mut PaneLeaseState, now_ms: u64) {
    if let Some(expired) = lease.expire_if_needed(now_ms) {
        let _ = attached
            .events
            .send(TerminalEvent::LeaseHolderChanged(expired));
    }
}

/// The pane's active lease holder, after expiring (and announcing) a lapsed one.
fn live_lease_holder(attached: &Attached, now_ms: u64) -> Option<String> {
    let mut lease = attached
        .control
        .lease
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    broadcast_expiry(attached, &mut lease, now_ms);
    lease.active_holder(now_ms)
}
