//! Multi-device memory sync session state machine (Lane MS-H).
//!
//! Pure, transport-agnostic state machine (zero I/O) driving the `memory_sync/1` protocol over a
//! Pen 2 peer stream. Both peers open with [MemorySyncSession::start] to exchange `Hello` frames,
//! negotiate either full-duplex incremental op streaming (`Streaming` / `AwaitAck`) or a chunked
//! state snapshot (`Snapshot`) whenever either peer's version vector falls behind the other's
//! compaction floor or requests a snapshot, and return to `Streaming` for live catch-up.

use std::io;

use goat2_contracts::limits::MEMORY_SYNC_SNAPSHOT_MAX_BYTES;
use goat2_contracts::{MemorySnapshotFile, MemorySyncFrame, MemorySyncOp, MemoryVersionVector};

/// Pen mesh capability token advertising multi-device memory sync v1.
pub const MESH_CAP_MEMORY_SYNC: &str = "memory_sync/1";

/// Wire protocol version carried in `MemorySyncFrame::Hello`.
pub const MEMORY_SYNC_PROTOCOL_VERSION: u32 = 1;

/// Maximum operations carried in a single `MemorySyncFrame::Ops` batch.
pub const MAX_OPS_PER_BATCH: usize = 256;

/// Maximum serialized payload bytes for a single `MemorySyncFrame::Ops` batch (2 MiB).
pub const MAX_BATCH_BYTES: usize = 2 * 1024 * 1024;

/// Maximum chunk count accepted or emitted for a single snapshot transfer.
pub const MAX_SNAPSHOT_CHUNKS: u32 = 2048;

/// Lifecycle phase of a [MemorySyncSession].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncPhase {
    Idle,
    Hello,
    Streaming,
    AwaitAck,
    Snapshot,
}

/// Which side opened the underlying memory-sync stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncRole {
    Initiator,
    Responder,
}

/// Side-effect instruction returned by [MemorySyncSession] for the host driver to execute.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SyncAction {
    SendFrame(MemorySyncFrame),
    ApplyOps {
        batch_id: String,
        ops: Vec<MemorySyncOp>,
        has_more: bool,
    },
    ApplySnapshotChunk {
        snapshot_id: String,
        seq: u32,
        total_chunks: u32,
        files: Vec<MemorySnapshotFile>,
        forgotten_lines: Vec<String>,
        vector: MemoryVersionVector,
    },
    PeerAcked {
        peer_device_id: String,
        vector: MemoryVersionVector,
    },
    NeedNextOpsBatch {
        peer_device_id: String,
        peer_vector: MemoryVersionVector,
    },
    NeedSnapshot {
        peer_device_id: String,
        since_vector: MemoryVersionVector,
    },
    CaughtUp {
        peer_device_id: String,
    },
    Fail {
        code: String,
        message: String,
    },
}

struct PendingPeerHello {
    device_id: String,
    vector: MemoryVersionVector,
    floor_vector: MemoryVersionVector,
    snapshot_needed: bool,
}

struct InboundSnapshotState {
    snapshot_id: String,
    next_seq: u32,
    total_chunks: u32,
    bytes_received: u64,
}

/// Transport-agnostic session state machine for one peer's memory sync stream.
pub struct MemorySyncSession {
    local_device_id: String,
    role: SyncRole,
    phase: SyncPhase,
    local_vector: MemoryVersionVector,
    local_floor: MemoryVersionVector,
    local_snapshot_needed: bool,
    peer_device_id: Option<String>,
    peer_vector: Option<MemoryVersionVector>,
    pending_peer_hello: Option<PendingPeerHello>,
    in_flight_batch_id: Option<String>,
    in_flight_has_more: bool,
    dirty_while_in_flight: bool,
    awaiting_inbound_snapshot: bool,
    outbound_snapshot_planned: bool,
    outbound_snapshot_id: Option<String>,
    inbound_snapshot: Option<InboundSnapshotState>,
}

impl MemorySyncSession {
    /// Creates a new session in [SyncPhase::Idle] for `local_device_id`.
    pub fn new(local_device_id: impl Into<String>, role: SyncRole) -> Self {
        Self {
            local_device_id: local_device_id.into(),
            role,
            phase: SyncPhase::Idle,
            local_vector: MemoryVersionVector::default(),
            local_floor: MemoryVersionVector::default(),
            local_snapshot_needed: false,
            peer_device_id: None,
            peer_vector: None,
            pending_peer_hello: None,
            in_flight_batch_id: None,
            in_flight_has_more: false,
            dirty_while_in_flight: false,
            awaiting_inbound_snapshot: false,
            outbound_snapshot_planned: false,
            outbound_snapshot_id: None,
            inbound_snapshot: None,
        }
    }

    pub fn role(&self) -> SyncRole {
        self.role
    }

    pub fn phase(&self) -> SyncPhase {
        self.phase
    }

    pub fn local_device_id(&self) -> &str {
        &self.local_device_id
    }

    pub fn local_vector(&self) -> &MemoryVersionVector {
        &self.local_vector
    }

    pub fn peer_device_id(&self) -> Option<&str> {
        self.peer_device_id.as_deref()
    }

    pub fn peer_vector(&self) -> Option<&MemoryVersionVector> {
        self.peer_vector.as_ref()
    }

    /// Starts the handshake from [SyncPhase::Idle], emitting our `Hello` frame and entering
    /// [SyncPhase::Hello]. Idempotent once started.
    ///
    /// If the peer's `Hello` arrived before `start` was called, the handshake completes
    /// immediately after our `Hello` is emitted.
    pub fn start(
        &mut self,
        local_vector: MemoryVersionVector,
        local_floor: MemoryVersionVector,
        local_snapshot_needed: bool,
    ) -> Vec<SyncAction> {
        if self.phase != SyncPhase::Idle {
            return Vec::new();
        }
        self.local_vector = local_vector.clone();
        self.local_floor = local_floor.clone();
        self.local_snapshot_needed = local_snapshot_needed;
        self.phase = SyncPhase::Hello;

        let mut actions = vec![SyncAction::SendFrame(MemorySyncFrame::Hello {
            protocol_version: MEMORY_SYNC_PROTOCOL_VERSION,
            device_id: self.local_device_id.clone(),
            vector: local_vector,
            floor_vector: local_floor,
            snapshot_needed: local_snapshot_needed,
        })];

        if let Some(peer_hello) = self.pending_peer_hello.take() {
            actions.extend(self.complete_handshake(peer_hello));
        }

        actions
    }

    /// Processes an incoming wire frame from the peer.
    pub fn on_frame(&mut self, frame: MemorySyncFrame) -> Vec<SyncAction> {
        match frame {
            MemorySyncFrame::Hello {
                protocol_version,
                device_id,
                vector,
                floor_vector,
                snapshot_needed,
            } => self.handle_hello(
                protocol_version,
                device_id,
                vector,
                floor_vector,
                snapshot_needed,
            ),
            MemorySyncFrame::Ops {
                batch_id,
                ops,
                has_more,
            } => self.handle_ops(batch_id, ops, has_more),
            MemorySyncFrame::Ack { batch_id, vector } => self.handle_ack(batch_id, vector),
            MemorySyncFrame::SnapshotRequest { since_vector } => {
                self.handle_snapshot_request(since_vector)
            }
            MemorySyncFrame::SnapshotChunk {
                snapshot_id,
                seq,
                total_chunks,
                files,
                forgotten_lines,
                vector,
            } => self.handle_snapshot_chunk(
                snapshot_id,
                seq,
                total_chunks,
                files,
                forgotten_lines,
                vector,
            ),
            MemorySyncFrame::SnapshotAck {
                snapshot_id,
                vector,
            } => self.handle_snapshot_ack(snapshot_id, vector),
            MemorySyncFrame::SyncError { code, message } => self.handle_sync_error(code, message),
        }
    }

    /// Sends the next outbound ops batch while in [SyncPhase::Streaming].
    ///
    /// If `ops` is empty and `has_more` is false, the session stays in [SyncPhase::Streaming] and
    /// emits [SyncAction::CaughtUp].
    pub fn send_ops_batch(
        &mut self,
        batch_id: String,
        ops: Vec<MemorySyncOp>,
        has_more: bool,
    ) -> Vec<SyncAction> {
        if self.phase != SyncPhase::Streaming {
            return vec![SyncAction::Fail {
                code: "invalid_state".into(),
                message: format!(
                    "cannot send ops batch in phase {:?} (expected Streaming)",
                    self.phase
                ),
            }];
        }

        let Some(peer_device_id) = self.peer_device_id.clone() else {
            return vec![SyncAction::Fail {
                code: "invalid_state".into(),
                message: "cannot send ops batch before peer handshake completed".into(),
            }];
        };

        if ops.is_empty() && !has_more {
            return vec![SyncAction::CaughtUp { peer_device_id }];
        }

        if batch_id.trim().is_empty() {
            return vec![SyncAction::Fail {
                code: "invalid_batch".into(),
                message: "outbound ops batch_id must be non-empty".into(),
            }];
        }

        if ops.len() > MAX_OPS_PER_BATCH {
            return vec![SyncAction::Fail {
                code: "batch_too_large".into(),
                message: format!(
                    "outbound ops batch has {} ops (max {MAX_OPS_PER_BATCH})",
                    ops.len()
                ),
            }];
        }

        if ops_exceed_batch_bytes(&ops) {
            return vec![SyncAction::Fail {
                code: "batch_too_large".into(),
                message: format!("outbound ops batch exceeds {MAX_BATCH_BYTES} bytes"),
            }];
        }

        self.in_flight_batch_id = Some(batch_id.clone());
        self.in_flight_has_more = has_more;
        self.dirty_while_in_flight = false;
        self.phase = SyncPhase::AwaitAck;

        vec![SyncAction::SendFrame(MemorySyncFrame::Ops {
            batch_id,
            ops,
            has_more,
        })]
    }

    /// Reports that an inbound ops batch has been durably applied locally, advancing our local
    /// vector and emitting `MemorySyncFrame::Ack`.
    pub fn ops_applied(
        &mut self,
        batch_id: String,
        new_local_vector: MemoryVersionVector,
    ) -> Vec<SyncAction> {
        if matches!(self.phase, SyncPhase::Idle | SyncPhase::Hello) {
            return vec![SyncAction::Fail {
                code: "invalid_state".into(),
                message: format!("cannot ack applied ops in phase {:?}", self.phase),
            }];
        }
        if batch_id.trim().is_empty() {
            return vec![SyncAction::Fail {
                code: "invalid_batch".into(),
                message: "applied ops batch_id must be non-empty".into(),
            }];
        }
        self.local_vector.merge(&new_local_vector);
        vec![SyncAction::SendFrame(MemorySyncFrame::Ack {
            batch_id,
            vector: new_local_vector,
        })]
    }

    /// Emits an outbound snapshot chunk to the peer and records the active outbound `snapshot_id`.
    pub fn send_snapshot_chunk(
        &mut self,
        snapshot_id: String,
        seq: u32,
        total_chunks: u32,
        files: Vec<MemorySnapshotFile>,
        forgotten_lines: Vec<String>,
        vector: MemoryVersionVector,
    ) -> Vec<SyncAction> {
        if self.peer_device_id.is_none() || matches!(self.phase, SyncPhase::Idle | SyncPhase::Hello)
        {
            return vec![SyncAction::Fail {
                code: "invalid_state".into(),
                message: format!("cannot send snapshot chunk in phase {:?}", self.phase),
            }];
        }
        if snapshot_id.trim().is_empty() {
            return vec![SyncAction::Fail {
                code: "invalid_snapshot".into(),
                message: "outbound snapshot_id must be non-empty".into(),
            }];
        }
        if total_chunks == 0 || total_chunks > MAX_SNAPSHOT_CHUNKS {
            return vec![SyncAction::Fail {
                code: "invalid_snapshot".into(),
                message: format!(
                    "outbound snapshot total_chunks {total_chunks} out of range 1..={MAX_SNAPSHOT_CHUNKS}"
                ),
            }];
        }
        if seq >= total_chunks {
            return vec![SyncAction::Fail {
                code: "invalid_snapshot".into(),
                message: format!("outbound snapshot seq {seq} >= total_chunks {total_chunks}"),
            }];
        }
        if measure_bytes_up_to(&(&files, &forgotten_lines), MEMORY_SYNC_SNAPSHOT_MAX_BYTES)
            .is_none()
        {
            return vec![SyncAction::Fail {
                code: "snapshot_too_large".into(),
                message: format!(
                    "outbound snapshot chunk exceeds {MEMORY_SYNC_SNAPSHOT_MAX_BYTES} bytes"
                ),
            }];
        }

        if self.phase == SyncPhase::AwaitAck {
            self.in_flight_batch_id = None;
            self.in_flight_has_more = false;
        }
        self.outbound_snapshot_planned = true;
        self.outbound_snapshot_id = Some(snapshot_id.clone());
        self.phase = SyncPhase::Snapshot;

        vec![SyncAction::SendFrame(MemorySyncFrame::SnapshotChunk {
            snapshot_id,
            seq,
            total_chunks,
            files,
            forgotten_lines,
            vector,
        })]
    }

    /// Reports that an inbound snapshot has been durably applied locally, clearing
    /// `local_snapshot_needed`, transitioning back to [SyncPhase::Streaming] (unless an outbound
    /// snapshot is still awaiting ack), and emitting `MemorySyncFrame::SnapshotAck`.
    pub fn snapshot_applied(
        &mut self,
        snapshot_id: String,
        new_local_vector: MemoryVersionVector,
    ) -> Vec<SyncAction> {
        if self.phase != SyncPhase::Snapshot {
            return vec![SyncAction::Fail {
                code: "invalid_state".into(),
                message: format!("cannot ack applied snapshot in phase {:?}", self.phase),
            }];
        }
        if snapshot_id.trim().is_empty() {
            return vec![SyncAction::Fail {
                code: "invalid_snapshot".into(),
                message: "applied snapshot_id must be non-empty".into(),
            }];
        }
        if let Some(ref inbound) = self.inbound_snapshot {
            if inbound.snapshot_id != snapshot_id {
                return vec![SyncAction::Fail {
                    code: "invalid_snapshot".into(),
                    message: format!(
                        "snapshot_applied id {snapshot_id:?} does not match active inbound snapshot {:?}",
                        inbound.snapshot_id
                    ),
                }];
            }
            if inbound.next_seq != inbound.total_chunks {
                return vec![SyncAction::Fail {
                    code: "incomplete_snapshot".into(),
                    message: format!(
                        "snapshot {snapshot_id:?} only received {}/{} chunks",
                        inbound.next_seq, inbound.total_chunks
                    ),
                }];
            }
        }

        self.local_vector.merge(&new_local_vector);
        self.local_snapshot_needed = false;
        self.awaiting_inbound_snapshot = false;
        self.inbound_snapshot = None;
        if self.outbound_snapshot_id.is_none() {
            self.phase = SyncPhase::Streaming;
        }

        vec![SyncAction::SendFrame(MemorySyncFrame::SnapshotAck {
            snapshot_id,
            vector: new_local_vector,
        })]
    }

    /// Notifies the session that a new local memory op has been written.
    ///
    /// - In [SyncPhase::Streaming], immediately emits [SyncAction::NeedNextOpsBatch].
    /// - In [SyncPhase::AwaitAck], records the write so [SyncAction::NeedNextOpsBatch] is emitted
    ///   automatically when the in-flight `Ack` arrives.
    pub fn notify_local_write(&mut self) -> Vec<SyncAction> {
        match self.phase {
            SyncPhase::Streaming => {
                let Some(peer_device_id) = self.peer_device_id.clone() else {
                    return Vec::new();
                };
                let peer_vector = self.peer_vector.clone().unwrap_or_default();
                vec![SyncAction::NeedNextOpsBatch {
                    peer_device_id,
                    peer_vector,
                }]
            }
            SyncPhase::AwaitAck => {
                self.dirty_while_in_flight = true;
                Vec::new()
            }
            SyncPhase::Idle | SyncPhase::Hello | SyncPhase::Snapshot => Vec::new(),
        }
    }

    /// Resets the session cleanly back to [SyncPhase::Idle] for reconnection.
    pub fn reset(&mut self) {
        self.phase = SyncPhase::Idle;
        self.local_vector = MemoryVersionVector::default();
        self.local_floor = MemoryVersionVector::default();
        self.local_snapshot_needed = false;
        self.peer_device_id = None;
        self.peer_vector = None;
        self.pending_peer_hello = None;
        self.in_flight_batch_id = None;
        self.in_flight_has_more = false;
        self.dirty_while_in_flight = false;
        self.awaiting_inbound_snapshot = false;
        self.outbound_snapshot_planned = false;
        self.outbound_snapshot_id = None;
        self.inbound_snapshot = None;
    }

    fn handle_hello(
        &mut self,
        protocol_version: u32,
        device_id: String,
        vector: MemoryVersionVector,
        floor_vector: MemoryVersionVector,
        snapshot_needed: bool,
    ) -> Vec<SyncAction> {
        match self.phase {
            SyncPhase::Idle | SyncPhase::Hello => {}
            other => {
                return self.fail_with_error(
                    "unexpected_frame",
                    format!("unexpected Hello frame in phase {other:?}"),
                );
            }
        }

        if protocol_version != MEMORY_SYNC_PROTOCOL_VERSION {
            return self.fail_with_error(
                "unsupported_protocol",
                format!(
                    "unsupported memory sync protocol version {protocol_version} (expected {MEMORY_SYNC_PROTOCOL_VERSION})"
                ),
            );
        }

        if device_id.trim().is_empty() || device_id == self.local_device_id {
            return self.fail_with_error(
                "invalid_peer",
                "peer device_id must be non-empty and differ from local device_id",
            );
        }

        let peer_hello = PendingPeerHello {
            device_id,
            vector,
            floor_vector,
            snapshot_needed,
        };

        if self.phase == SyncPhase::Idle {
            if self.pending_peer_hello.is_some() {
                return self.fail_with_error(
                    "unexpected_frame",
                    "duplicate Hello frame received before local start",
                );
            }
            self.pending_peer_hello = Some(peer_hello);
            return Vec::new();
        }

        self.complete_handshake(peer_hello)
    }

    fn complete_handshake(&mut self, peer: PendingPeerHello) -> Vec<SyncAction> {
        let we_need_snapshot =
            self.local_snapshot_needed || self.local_vector.is_behind(&peer.floor_vector);
        let peer_needs_snapshot = peer.snapshot_needed || peer.vector.is_behind(&self.local_floor);

        self.peer_device_id = Some(peer.device_id.clone());
        self.peer_vector = Some(peer.vector.clone());

        if we_need_snapshot {
            self.phase = SyncPhase::Snapshot;
            self.awaiting_inbound_snapshot = true;
            let mut actions = vec![SyncAction::SendFrame(MemorySyncFrame::SnapshotRequest {
                since_vector: self.local_vector.clone(),
            })];
            if peer_needs_snapshot {
                self.outbound_snapshot_planned = true;
                actions.push(SyncAction::NeedSnapshot {
                    peer_device_id: peer.device_id,
                    since_vector: peer.vector,
                });
            }
            actions
        } else if peer_needs_snapshot {
            self.phase = SyncPhase::Snapshot;
            self.outbound_snapshot_planned = true;
            vec![SyncAction::NeedSnapshot {
                peer_device_id: peer.device_id,
                since_vector: peer.vector,
            }]
        } else {
            self.phase = SyncPhase::Streaming;
            vec![
                SyncAction::PeerAcked {
                    peer_device_id: peer.device_id.clone(),
                    vector: peer.vector.clone(),
                },
                SyncAction::NeedNextOpsBatch {
                    peer_device_id: peer.device_id,
                    peer_vector: peer.vector,
                },
            ]
        }
    }

    fn handle_ops(
        &mut self,
        batch_id: String,
        ops: Vec<MemorySyncOp>,
        has_more: bool,
    ) -> Vec<SyncAction> {
        if !matches!(self.phase, SyncPhase::Streaming | SyncPhase::AwaitAck) {
            return self.fail_with_error(
                "unexpected_frame",
                format!("unexpected Ops frame in phase {:?}", self.phase),
            );
        }

        if batch_id.trim().is_empty() {
            return self.fail_with_error("invalid_batch", "Ops batch_id must be non-empty");
        }

        if ops.len() > MAX_OPS_PER_BATCH {
            return self.fail_with_error(
                "batch_too_large",
                format!(
                    "Ops batch {batch_id:?} has {} ops (max {MAX_OPS_PER_BATCH})",
                    ops.len()
                ),
            );
        }

        if ops_exceed_batch_bytes(&ops) {
            return self.fail_with_error(
                "batch_too_large",
                format!("Ops batch {batch_id:?} exceeds {MAX_BATCH_BYTES} bytes"),
            );
        }

        vec![SyncAction::ApplyOps {
            batch_id,
            ops,
            has_more,
        }]
    }

    fn handle_ack(&mut self, batch_id: String, vector: MemoryVersionVector) -> Vec<SyncAction> {
        if self.phase != SyncPhase::AwaitAck {
            return self.fail_with_error(
                "unexpected_ack",
                format!(
                    "unexpected Ack for batch {batch_id:?} in phase {:?}",
                    self.phase
                ),
            );
        }

        if self.in_flight_batch_id.as_deref() != Some(batch_id.as_str()) {
            return self.fail_with_error(
                "unexpected_ack",
                format!(
                    "Ack batch_id {batch_id:?} does not match in-flight batch {:?}",
                    self.in_flight_batch_id
                ),
            );
        }

        let peer_device_id = self.peer_device_id.clone().unwrap_or_default();
        let peer_vector = self
            .peer_vector
            .get_or_insert_with(MemoryVersionVector::default);
        peer_vector.merge(&vector);
        let merged_peer_vector = peer_vector.clone();

        let should_continue = self.in_flight_has_more || self.dirty_while_in_flight;
        self.in_flight_batch_id = None;
        self.in_flight_has_more = false;
        self.dirty_while_in_flight = false;
        self.phase = SyncPhase::Streaming;

        let mut actions = vec![SyncAction::PeerAcked {
            peer_device_id: peer_device_id.clone(),
            vector: merged_peer_vector.clone(),
        }];

        if should_continue {
            actions.push(SyncAction::NeedNextOpsBatch {
                peer_device_id,
                peer_vector: merged_peer_vector,
            });
        } else {
            actions.push(SyncAction::CaughtUp { peer_device_id });
        }

        actions
    }

    fn handle_snapshot_request(&mut self, since_vector: MemoryVersionVector) -> Vec<SyncAction> {
        if !matches!(
            self.phase,
            SyncPhase::Hello | SyncPhase::Streaming | SyncPhase::AwaitAck | SyncPhase::Snapshot
        ) {
            return self.fail_with_error(
                "unexpected_frame",
                format!("unexpected SnapshotRequest in phase {:?}", self.phase),
            );
        }

        let Some(peer_device_id) = self.peer_device_id.clone() else {
            return self.fail_with_error(
                "unexpected_frame",
                "received SnapshotRequest before peer Hello",
            );
        };

        // If an outbound snapshot was already planned during Hello or is currently in flight,
        // deduplicate this redundant request so we never send the snapshot twice or clobber
        // `outbound_snapshot_id` before the peer's SnapshotAck arrives.
        if self.outbound_snapshot_planned || self.outbound_snapshot_id.is_some() {
            return Vec::new();
        }

        if self.phase == SyncPhase::AwaitAck {
            self.in_flight_batch_id = None;
            self.in_flight_has_more = false;
        }
        self.phase = SyncPhase::Snapshot;
        self.outbound_snapshot_planned = true;

        vec![SyncAction::NeedSnapshot {
            peer_device_id,
            since_vector,
        }]
    }

    fn handle_snapshot_chunk(
        &mut self,
        snapshot_id: String,
        seq: u32,
        total_chunks: u32,
        files: Vec<MemorySnapshotFile>,
        forgotten_lines: Vec<String>,
        vector: MemoryVersionVector,
    ) -> Vec<SyncAction> {
        if self.peer_device_id.is_none()
            || !matches!(
                self.phase,
                SyncPhase::Snapshot | SyncPhase::Streaming | SyncPhase::AwaitAck
            )
        {
            return self.fail_with_error(
                "unexpected_frame",
                format!("unexpected SnapshotChunk in phase {:?}", self.phase),
            );
        }

        if snapshot_id.trim().is_empty() {
            return self.fail_with_error(
                "invalid_snapshot",
                "SnapshotChunk snapshot_id must be non-empty",
            );
        }

        if total_chunks == 0 || total_chunks > MAX_SNAPSHOT_CHUNKS {
            return self.fail_with_error(
                "invalid_snapshot",
                format!(
                    "SnapshotChunk total_chunks {total_chunks} out of range 1..={MAX_SNAPSHOT_CHUNKS}"
                ),
            );
        }

        if seq >= total_chunks {
            return self.fail_with_error(
                "invalid_snapshot",
                format!("SnapshotChunk seq {seq} >= total_chunks {total_chunks}"),
            );
        }

        let prev_bytes = match self.inbound_snapshot {
            None => {
                if seq != 0 {
                    return self.fail_with_error(
                        "out_of_order_snapshot",
                        format!("expected initial snapshot chunk seq 0, got {seq}"),
                    );
                }
                0
            }
            Some(ref state) => {
                if state.snapshot_id != snapshot_id {
                    return self.fail_with_error(
                        "invalid_snapshot",
                        format!(
                            "unexpected snapshot_id {snapshot_id:?} while receiving {:?}",
                            state.snapshot_id
                        ),
                    );
                }
                if state.total_chunks != total_chunks {
                    return self.fail_with_error(
                        "invalid_snapshot",
                        format!(
                            "snapshot {snapshot_id:?} total_chunks changed from {} to {total_chunks}",
                            state.total_chunks
                        ),
                    );
                }
                if seq != state.next_seq {
                    return self.fail_with_error(
                        "out_of_order_snapshot",
                        format!(
                            "expected snapshot chunk seq {} for {snapshot_id:?}, got {seq}",
                            state.next_seq
                        ),
                    );
                }
                state.bytes_received
            }
        };

        let remaining_budget = MEMORY_SYNC_SNAPSHOT_MAX_BYTES.saturating_sub(prev_bytes);
        let Some(chunk_bytes) = measure_bytes_up_to(&(&files, &forgotten_lines), remaining_budget)
        else {
            return self.fail_with_error(
                "snapshot_too_large",
                format!("snapshot {snapshot_id:?} exceeds {MEMORY_SYNC_SNAPSHOT_MAX_BYTES} bytes"),
            );
        };

        if self.phase == SyncPhase::AwaitAck {
            self.in_flight_batch_id = None;
            self.in_flight_has_more = false;
            self.dirty_while_in_flight = true;
        }
        self.phase = SyncPhase::Snapshot;
        self.awaiting_inbound_snapshot = true;
        self.inbound_snapshot = Some(InboundSnapshotState {
            snapshot_id: snapshot_id.clone(),
            next_seq: seq + 1,
            total_chunks,
            bytes_received: prev_bytes + chunk_bytes,
        });

        vec![SyncAction::ApplySnapshotChunk {
            snapshot_id,
            seq,
            total_chunks,
            files,
            forgotten_lines,
            vector,
        }]
    }

    fn handle_snapshot_ack(
        &mut self,
        snapshot_id: String,
        vector: MemoryVersionVector,
    ) -> Vec<SyncAction> {
        if self.phase != SyncPhase::Snapshot {
            return self.fail_with_error(
                "unexpected_frame",
                format!("unexpected SnapshotAck in phase {:?}", self.phase),
            );
        }

        if self.outbound_snapshot_id.as_deref() != Some(snapshot_id.as_str()) {
            return self.fail_with_error(
                "unexpected_snapshot_ack",
                format!(
                    "SnapshotAck id {snapshot_id:?} does not match outbound snapshot {:?}",
                    self.outbound_snapshot_id
                ),
            );
        }

        self.outbound_snapshot_planned = false;
        self.outbound_snapshot_id = None;
        let peer_device_id = self.peer_device_id.clone().unwrap_or_default();
        let peer_vector = self
            .peer_vector
            .get_or_insert_with(MemoryVersionVector::default);
        peer_vector.merge(&vector);
        let merged_peer_vector = peer_vector.clone();

        let mut actions = vec![SyncAction::PeerAcked {
            peer_device_id: peer_device_id.clone(),
            vector: merged_peer_vector.clone(),
        }];

        if !self.awaiting_inbound_snapshot && self.inbound_snapshot.is_none() {
            self.phase = SyncPhase::Streaming;
            actions.push(SyncAction::NeedNextOpsBatch {
                peer_device_id,
                peer_vector: merged_peer_vector,
            });
        }

        actions
    }

    fn handle_sync_error(&mut self, code: String, message: String) -> Vec<SyncAction> {
        self.clear_in_flight();
        vec![SyncAction::Fail { code, message }]
    }

    fn fail_with_error(
        &mut self,
        code: impl Into<String>,
        message: impl Into<String>,
    ) -> Vec<SyncAction> {
        let code = code.into();
        let message = message.into();
        self.clear_in_flight();
        vec![
            SyncAction::SendFrame(MemorySyncFrame::SyncError {
                code: code.clone(),
                message: message.clone(),
            }),
            SyncAction::Fail { code, message },
        ]
    }

    fn clear_in_flight(&mut self) {
        self.in_flight_batch_id = None;
        self.in_flight_has_more = false;
        self.dirty_while_in_flight = false;
        self.awaiting_inbound_snapshot = false;
        self.outbound_snapshot_planned = false;
        self.outbound_snapshot_id = None;
        self.inbound_snapshot = None;
        if self.peer_device_id.is_some()
            && matches!(self.phase, SyncPhase::AwaitAck | SyncPhase::Snapshot)
        {
            self.phase = SyncPhase::Streaming;
        }
    }
}

/// Maximum overhead above [MAX_BATCH_BYTES] allowed for per-op JSON envelope metadata.
const MAX_BATCH_METADATA_SLACK_BYTES: u64 = 256 * 1024;

fn ops_exceed_batch_bytes(ops: &[MemorySyncOp]) -> bool {
    let body_bytes: usize = ops
        .iter()
        .map(|op| op.body.as_ref().map_or(0, String::len))
        .fold(0usize, usize::saturating_add);
    if body_bytes > MAX_BATCH_BYTES {
        return true;
    }
    let wire_limit = (MAX_BATCH_BYTES as u64).saturating_add(MAX_BATCH_METADATA_SLACK_BYTES);
    measure_bytes_up_to(ops, wire_limit).is_none()
}

struct ByteCounter {
    bytes: u64,
    limit: u64,
}

impl io::Write for ByteCounter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.bytes = self.bytes.saturating_add(buf.len() as u64);
        if self.bytes > self.limit {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "payload exceeds byte limit",
            ));
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn measure_bytes_up_to<T: serde::Serialize + ?Sized>(value: &T, limit: u64) -> Option<u64> {
    let mut counter = ByteCounter { bytes: 0, limit };
    serde_json::to_writer(&mut counter, value).ok()?;
    (counter.bytes <= limit).then_some(counter.bytes)
}

#[cfg(test)]
#[path = "memory_sync_tests.rs"]
mod memory_sync_tests;
