//! Control-plane lease coordination for Slack Socket Mode connections.
//!
//! Each Slack connection coordinates Socket Mode ownership under canonical key
//! `slack.socket/<connectionId>` with strictly monotonic `lease_seq` fencing tokens derived from
//! [`goat2_control::ControlState`].
//!
//! [`OpenRaftControlLeaseBackend`] delegates lease mutations and reads to the host's replicated
//! OpenRaft [`crate::control_plane::ControlPlaneHandle`] when active, and falls back cleanly to
//! [`InMemoryControlLeaseBackend`] (with persisted SQLite fence-floor continuity via
//! [`SlackLeaseBackend::seed_min_fence`]) when the control plane is disabled in single-node mode.
//!
//! Under opt-in multi-node `GOAT2_CONTROL_PLANE`, the active OpenRaft leader owns the Slack
//! Socket Mode lease while followers remain in standby recovery until leadership transfers
//! (preventing split-brain connections without requiring cross-node RPC lease forwarding).

use std::collections::BTreeMap;
use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use goat2_contracts::SlackLeaseState;
use goat2_control::node::ProposeError;
use goat2_control::state::{Command, ControlEntry, ControlState, Lease, Response};

use crate::control_plane::{ControlPlaneError, ControlPlaneHandle, ControlPlaneState};

/// Default TTL (milliseconds) for a Slack Socket Mode control lease.
pub const DEFAULT_SLACK_LEASE_TTL_MS: u64 = 15_000;
/// Default timeout for synchronous bridges into async OpenRaft control-plane operations.
const DEFAULT_CONTROL_OP_TIMEOUT: Duration = Duration::from_secs(5);

/// Canonical control-record lease key for a Slack Socket Mode connection.
pub fn slack_socket_lease_key(connection_id: &str) -> String {
    format!("slack.socket/{connection_id}")
}

/// Errors produced by Slack lease operations or fence verification.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum LeaseError {
    #[error("slack socket lease is currently held by {holder} (fence {current_fence})")]
    HeldByOther {
        holder: String,
        current_fence: u64,
        expires_at_ms: u64,
    },
    #[error("stale slack lease fence {expected} (current: {current:?})")]
    StaleFence { expected: u64, current: Option<u64> },
    #[error("slack lease fence {lease_seq} expired at {expires_at_ms} (now {now_ms})")]
    Expired {
        lease_seq: u64,
        expires_at_ms: u64,
        now_ms: u64,
    },
    #[error("slack socket lease is not held")]
    NotHeld,
    #[error("slack socket lease holder mismatch: expected {expected}, actual {actual}")]
    WrongHolder { expected: String, actual: String },
    #[error("node is not the OpenRaft cluster leader (leader: {leader_id:?})")]
    NotLeader { leader_id: Option<u64> },
    #[error("lease backend error: {0}")]
    Backend(String),
}

/// Backend abstraction for applying control-record lease commands.
///
/// Works in-process with [`InMemoryControlLeaseBackend`] (`ControlState`) for single-node
/// fencing with SQLite fence-floor continuity across restarts, and serves as the seam for a
/// future replicated `goat2_control::ControlNode` backend without changing coordinator callers.
pub trait SlackLeaseBackend: Send + Sync {
    fn apply_command(&self, now_ms: u64, cmd: Command) -> Result<Response, LeaseError>;
    fn current_lease(&self, key: &str) -> Result<Option<Lease>, LeaseError>;
    fn clock_ms(&self) -> Result<u64, LeaseError>;
    /// Seeds a minimum observed fence floor so subsequent lease acquisitions receive strictly
    /// higher `lease_seq` tokens after a single-node restart. Replicated backends with durable
    /// Raft indices may keep the default no-op implementation.
    fn seed_min_fence(&self, _min_fence: u64) {}
}

struct InMemoryState {
    next_index: u64,
    state: ControlState,
}

/// Deterministic single-node [`SlackLeaseBackend`] backed directly by [`ControlState`].
pub struct InMemoryControlLeaseBackend {
    inner: Mutex<InMemoryState>,
}

impl Default for InMemoryControlLeaseBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl InMemoryControlLeaseBackend {
    pub fn new() -> Self {
        Self::starting_at(1)
    }

    /// Creates an in-memory lease backend whose next issued control index is at least
    /// `min_next_index.max(1)`.
    pub fn starting_at(min_next_index: u64) -> Self {
        Self {
            inner: Mutex::new(InMemoryState {
                next_index: min_next_index.max(1),
                state: ControlState::default(),
            }),
        }
    }

    /// Snapshot of the underlying control state (useful for diagnostics and tests).
    pub fn snapshot(&self) -> ControlState {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .state
            .clone()
    }
}

impl SlackLeaseBackend for InMemoryControlLeaseBackend {
    fn apply_command(&self, now_ms: u64, cmd: Command) -> Result<Response, LeaseError> {
        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let index = guard.next_index;
        guard.next_index = guard.next_index.saturating_add(1);
        let entry = ControlEntry::new(now_ms, &cmd);
        Ok(guard.state.apply(index, &entry))
    }

    fn current_lease(&self, key: &str) -> Result<Option<Lease>, LeaseError> {
        let guard = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        Ok(guard.state.leases.get(key).cloned())
    }

    fn clock_ms(&self) -> Result<u64, LeaseError> {
        let guard = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        Ok(guard.state.clock_ms)
    }

    fn seed_min_fence(&self, min_fence: u64) {
        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.next_index = guard.next_index.max(min_fence.saturating_add(1));
    }
}

enum ControlPlaneSource {
    Direct(Arc<ControlPlaneHandle>),
    Dynamic(Arc<dyn Fn() -> Arc<ControlPlaneHandle> + Send + Sync>),
}

/// Replicated [`SlackLeaseBackend`] backed by the host's OpenRaft [`ControlPlaneHandle`].
///
/// When the control plane is [`ControlPlaneState::Active`] with a live `ControlNode`, lease
/// mutations are proposed through OpenRaft (`ControlPlaneHandle::propose`) and reads come from
/// the replicated state machine (`ControlNode::read`).
///
/// When the control plane is [`ControlPlaneState::Disabled`] (single-node mode), operations fall
/// back cleanly to [`InMemoryControlLeaseBackend`] while preserving the persisted SQLite fence
/// floor via [`SlackLeaseBackend::seed_min_fence`]. Fail-closed control-plane states
/// (`Superseded`, `Failed`, `Stopped`) return [`LeaseError::Backend`].
pub struct OpenRaftControlLeaseBackend {
    source: ControlPlaneSource,
    fallback: InMemoryControlLeaseBackend,
    runtime: Option<tokio::runtime::Handle>,
    op_timeout: Duration,
}

impl OpenRaftControlLeaseBackend {
    /// Creates a backend bound to a specific [`ControlPlaneHandle`].
    pub fn new(control_plane: Arc<ControlPlaneHandle>) -> Self {
        Self {
            source: ControlPlaneSource::Direct(control_plane),
            fallback: InMemoryControlLeaseBackend::new(),
            runtime: tokio::runtime::Handle::try_current().ok(),
            op_timeout: DEFAULT_CONTROL_OP_TIMEOUT,
        }
    }

    /// Creates a backend whose [`ControlPlaneHandle`] is resolved dynamically (used by `Host`
    /// where the control plane may be attached after `Host::new`).
    pub fn with_dynamic(provider: Arc<dyn Fn() -> Arc<ControlPlaneHandle> + Send + Sync>) -> Self {
        Self {
            source: ControlPlaneSource::Dynamic(provider),
            fallback: InMemoryControlLeaseBackend::new(),
            runtime: tokio::runtime::Handle::try_current().ok(),
            op_timeout: DEFAULT_CONTROL_OP_TIMEOUT,
        }
    }

    /// Overrides the timeout applied to synchronous bridges into async Raft operations.
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.op_timeout = timeout.max(Duration::from_millis(50));
        self
    }

    /// Returns the currently resolved [`ControlPlaneHandle`].
    pub fn control_plane(&self) -> Arc<ControlPlaneHandle> {
        match &self.source {
            ControlPlaneSource::Direct(handle) => Arc::clone(handle),
            ControlPlaneSource::Dynamic(provider) => provider(),
        }
    }

    /// Returns `true` when the backing OpenRaft control plane is active with a live node.
    pub fn is_raft_active(&self) -> bool {
        let cp = self.control_plane();
        cp.is_active() && cp.node().is_some()
    }

    /// Direct access to the single-node fallback backend (useful for diagnostics and tests).
    pub fn fallback(&self) -> &InMemoryControlLeaseBackend {
        &self.fallback
    }

    /// Async version of [`SlackLeaseBackend::apply_command`] (avoids blocking Tokio worker threads).
    pub async fn apply_command_async(
        &self,
        now_ms: u64,
        cmd: Command,
    ) -> Result<Response, LeaseError> {
        let cp = self.control_plane();
        match cp.state() {
            ControlPlaneState::Active => {
                if cp.node().is_none() {
                    return Err(LeaseError::Backend(
                        "control plane reported active without a live node".into(),
                    ));
                }
                let (_index, resp) = cp.propose(cmd).await.map_err(map_control_plane_error)?;
                Ok(resp)
            }
            ControlPlaneState::Disabled => self.fallback.apply_command(now_ms, cmd),
            other => Err(LeaseError::Backend(format!(
                "control plane unavailable for lease command ({other:?})"
            ))),
        }
    }

    /// Linearizable async version of [`SlackLeaseBackend::current_lease`].
    ///
    /// When the OpenRaft control plane is active, commits a linearizable barrier through the
    /// quorum-backed leader before reading the state machine so a partitioned former leader can
    /// never serve stale lease state.
    pub async fn current_lease_async(&self, key: &str) -> Result<Option<Lease>, LeaseError> {
        let cp = self.control_plane();
        match cp.state() {
            ControlPlaneState::Active => {
                let Some(node) = cp.node() else {
                    return Err(LeaseError::Backend(
                        "control plane reported active without a live node".into(),
                    ));
                };
                node.raft().write_blank().await.map_err(|raft_err| {
                    if let Some(fwd) = raft_err.forward_to_leader() {
                        LeaseError::NotLeader {
                            leader_id: fwd.leader_id,
                        }
                    } else {
                        LeaseError::Backend(raft_err.to_string())
                    }
                })?;
                let key = key.to_owned();
                Ok(node.read(|s| s.leases.get(&key).cloned()).await)
            }
            ControlPlaneState::Disabled => self.fallback.current_lease(key),
            other => Err(LeaseError::Backend(format!(
                "control plane unavailable for lease read ({other:?})"
            ))),
        }
    }

    /// Waits up to `timeout` for an OpenRaft leadership or term change (or returns immediately if
    /// this node is already the leader). Falls back to sleeping `timeout` when Raft is disabled.
    pub async fn wait_leadership_change(&self, timeout: Duration) -> bool {
        let cp = self.control_plane();
        let Some(node) = cp.node() else {
            tokio::time::sleep(timeout).await;
            return false;
        };
        let snap = node
            .raft()
            .wait(Some(Duration::from_millis(200)))
            .metrics(|_| true, "slack leadership snapshot")
            .await
            .ok();
        let Some(snap) = snap else {
            tokio::time::sleep(timeout).await;
            return false;
        };
        if snap.state.is_leader() {
            return true;
        }
        let prev_leader = snap.current_leader;
        let prev_term = snap.current_term;
        node.raft()
            .wait(Some(timeout))
            .metrics(
                |m| {
                    m.state.is_leader()
                        || m.current_leader != prev_leader
                        || m.current_term != prev_term
                },
                "slack leadership change",
            )
            .await
            .is_ok()
    }

    /// Async version of [`SlackLeaseBackend::clock_ms`].
    pub async fn clock_ms_async(&self) -> Result<u64, LeaseError> {
        let cp = self.control_plane();
        match cp.state() {
            ControlPlaneState::Active => {
                let Some(node) = cp.node() else {
                    return Err(LeaseError::Backend(
                        "control plane reported active without a live node".into(),
                    ));
                };
                Ok(node.read(|s| s.clock_ms).await)
            }
            ControlPlaneState::Disabled => self.fallback.clock_ms(),
            other => Err(LeaseError::Backend(format!(
                "control plane unavailable for clock read ({other:?})"
            ))),
        }
    }

    /// Linearizable fence check through the Raft leader when active, or fallback check when disabled.
    pub async fn check_fence_linearizable(
        &self,
        connection_id: &str,
        holder: &str,
        fence: u64,
        now_ms: u64,
    ) -> Result<bool, LeaseError> {
        let key = slack_socket_lease_key(connection_id);
        let cp = self.control_plane();
        match cp.state() {
            ControlPlaneState::Active => {
                let Some(node) = cp.node() else {
                    return Err(LeaseError::Backend(
                        "control plane reported active without a live node".into(),
                    ));
                };
                node.check_fence(&key, holder, fence)
                    .await
                    .map_err(|err| LeaseError::Backend(err.to_string()))
            }
            ControlPlaneState::Disabled => {
                let state = self.fallback.snapshot();
                Ok(state.lease_fence_ok(&key, holder, fence, now_ms))
            }
            other => Err(LeaseError::Backend(format!(
                "control plane unavailable for fence check ({other:?})"
            ))),
        }
    }

    fn run_async<F, T>(&self, fut: F) -> Result<T, LeaseError>
    where
        F: Future<Output = Result<T, LeaseError>> + Send + 'static,
        T: Send + 'static,
    {
        let timeout = self.op_timeout;
        let bounded = async move {
            tokio::time::timeout(timeout, fut).await.map_err(|_| {
                LeaseError::Backend("control plane lease operation timed out".into())
            })?
        };

        match tokio::runtime::Handle::try_current() {
            Ok(handle) if handle.runtime_flavor() == tokio::runtime::RuntimeFlavor::MultiThread => {
                tokio::task::block_in_place(|| handle.block_on(bounded))
            }
            Ok(_) => Err(LeaseError::Backend(
                "synchronous OpenRaft lease call is not supported on a current-thread Tokio runtime; use async or spawn_blocking".into(),
            )),
            Err(_) => {
                if let Some(handle) = self.runtime.clone() {
                    handle.block_on(bounded)
                } else {
                    let rt = tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()
                        .map_err(|err| LeaseError::Backend(err.to_string()))?;
                    rt.block_on(bounded)
                }
            }
        }
    }
}

fn map_control_plane_error(err: ControlPlaneError) -> LeaseError {
    if let ControlPlaneError::Propose(ProposeError::Raft(ref raft_err)) = err
        && let Some(fwd) = raft_err.forward_to_leader()
    {
        return LeaseError::NotLeader {
            leader_id: fwd.leader_id,
        };
    }
    LeaseError::Backend(err.to_string())
}

impl SlackLeaseBackend for OpenRaftControlLeaseBackend {
    fn apply_command(&self, now_ms: u64, cmd: Command) -> Result<Response, LeaseError> {
        let cp = self.control_plane();
        match cp.state() {
            ControlPlaneState::Active => {
                if cp.node().is_none() {
                    return Err(LeaseError::Backend(
                        "control plane reported active without a live node".into(),
                    ));
                }
                self.run_async(async move {
                    let (_idx, resp) = cp.propose(cmd).await.map_err(map_control_plane_error)?;
                    Ok(resp)
                })
            }
            ControlPlaneState::Disabled => self.fallback.apply_command(now_ms, cmd),
            other => Err(LeaseError::Backend(format!(
                "control plane unavailable for lease command ({other:?})"
            ))),
        }
    }

    fn current_lease(&self, key: &str) -> Result<Option<Lease>, LeaseError> {
        let cp = self.control_plane();
        match cp.state() {
            ControlPlaneState::Active => {
                let Some(node) = cp.node() else {
                    return Err(LeaseError::Backend(
                        "control plane reported active without a live node".into(),
                    ));
                };
                let key = key.to_owned();
                self.run_async(async move {
                    node.raft().write_blank().await.map_err(|raft_err| {
                        if let Some(fwd) = raft_err.forward_to_leader() {
                            LeaseError::NotLeader {
                                leader_id: fwd.leader_id,
                            }
                        } else {
                            LeaseError::Backend(raft_err.to_string())
                        }
                    })?;
                    Ok(node.read(|s| s.leases.get(&key).cloned()).await)
                })
            }
            ControlPlaneState::Disabled => self.fallback.current_lease(key),
            other => Err(LeaseError::Backend(format!(
                "control plane unavailable for lease read ({other:?})"
            ))),
        }
    }

    fn clock_ms(&self) -> Result<u64, LeaseError> {
        let cp = self.control_plane();
        match cp.state() {
            ControlPlaneState::Active => {
                let Some(node) = cp.node() else {
                    return Err(LeaseError::Backend(
                        "control plane reported active without a live node".into(),
                    ));
                };
                self.run_async(async move { Ok(node.read(|s| s.clock_ms).await) })
            }
            ControlPlaneState::Disabled => self.fallback.clock_ms(),
            other => Err(LeaseError::Backend(format!(
                "control plane unavailable for clock read ({other:?})"
            ))),
        }
    }

    fn seed_min_fence(&self, min_fence: u64) {
        self.fallback.seed_min_fence(min_fence);
    }
}

/// Coordinates `slack.socket/<connectionId>` ownership and monotonic `lease_seq` fencing.
pub struct SlackLeaseCoordinator {
    backend: Arc<dyn SlackLeaseBackend>,
    default_ttl_ms: u64,
    highest_seen_fence: Mutex<BTreeMap<String, u64>>,
    acquired_at: Mutex<BTreeMap<(String, u64), u64>>,
}

impl SlackLeaseCoordinator {
    pub fn new(backend: Arc<dyn SlackLeaseBackend>) -> Self {
        Self::with_ttl(backend, DEFAULT_SLACK_LEASE_TTL_MS)
    }

    pub fn in_memory() -> Self {
        Self::new(Arc::new(InMemoryControlLeaseBackend::new()))
    }

    pub fn with_ttl(backend: Arc<dyn SlackLeaseBackend>, default_ttl_ms: u64) -> Self {
        Self {
            backend,
            default_ttl_ms: default_ttl_ms.max(1),
            highest_seen_fence: Mutex::new(BTreeMap::new()),
            acquired_at: Mutex::new(BTreeMap::new()),
        }
    }

    pub fn default_ttl_ms(&self) -> u64 {
        self.default_ttl_ms
    }

    /// Acquires `slack.socket/<connectionId>` for `holder_machine_id`.
    pub fn acquire(
        &self,
        connection_id: &str,
        holder_machine_id: &str,
        now_ms: u64,
    ) -> Result<SlackLeaseState, LeaseError> {
        self.acquire_with_ttl(
            connection_id,
            holder_machine_id,
            self.default_ttl_ms,
            now_ms,
        )
    }

    /// Acquires `slack.socket/<connectionId>` with an explicit TTL.
    pub fn acquire_with_ttl(
        &self,
        connection_id: &str,
        holder_machine_id: &str,
        ttl_ms: u64,
        now_ms: u64,
    ) -> Result<SlackLeaseState, LeaseError> {
        let key = slack_socket_lease_key(connection_id);
        let resp = self.backend.apply_command(
            now_ms,
            Command::LeaseAcquire {
                key: key.clone(),
                holder: holder_machine_id.to_owned(),
                ttl_ms,
            },
        )?;
        match resp {
            Response::LeaseGranted {
                fence,
                expires_at_ms,
            } => {
                self.record_highest_fence(connection_id, fence);
                let acquired_at_ms = {
                    let mut acquired = self
                        .acquired_at
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    *acquired
                        .entry((connection_id.to_owned(), fence))
                        .or_insert(now_ms)
                };
                Ok(SlackLeaseState {
                    connection_id: connection_id.to_owned(),
                    lease_key: key,
                    holder_machine_id: Some(holder_machine_id.to_owned()),
                    lease_seq: fence,
                    acquired_at_ms: Some(acquired_at_ms),
                    expires_at_ms: Some(expires_at_ms),
                    active: true,
                })
            }
            Response::LeaseHeld {
                holder,
                fence,
                expires_at_ms,
            } => {
                self.record_highest_fence(connection_id, fence);
                Err(LeaseError::HeldByOther {
                    holder,
                    current_fence: fence,
                    expires_at_ms,
                })
            }
            other => Err(LeaseError::Backend(format!(
                "unexpected control response to LeaseAcquire: {other:?}"
            ))),
        }
    }

    /// Renews an existing lease held by `holder_machine_id` at `lease_seq`.
    pub fn renew(
        &self,
        connection_id: &str,
        holder_machine_id: &str,
        lease_seq: u64,
        now_ms: u64,
    ) -> Result<SlackLeaseState, LeaseError> {
        self.renew_with_ttl(
            connection_id,
            holder_machine_id,
            lease_seq,
            self.default_ttl_ms,
            now_ms,
        )
    }

    /// Renews an existing lease with an explicit TTL.
    pub fn renew_with_ttl(
        &self,
        connection_id: &str,
        holder_machine_id: &str,
        lease_seq: u64,
        ttl_ms: u64,
        now_ms: u64,
    ) -> Result<SlackLeaseState, LeaseError> {
        if let Some(highest) = self.highest_fence(connection_id)
            && lease_seq < highest
        {
            return Err(LeaseError::StaleFence {
                expected: lease_seq,
                current: Some(highest),
            });
        }

        let key = slack_socket_lease_key(connection_id);
        let resp = self.backend.apply_command(
            now_ms,
            Command::LeaseRenew {
                key: key.clone(),
                holder: holder_machine_id.to_owned(),
                fence: lease_seq,
                ttl_ms,
            },
        )?;
        match resp {
            Response::LeaseGranted {
                fence,
                expires_at_ms,
            } => {
                self.record_highest_fence(connection_id, fence);
                let acquired_at_ms = self
                    .acquired_at
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .get(&(connection_id.to_owned(), fence))
                    .copied()
                    .unwrap_or(now_ms);
                Ok(SlackLeaseState {
                    connection_id: connection_id.to_owned(),
                    lease_key: key,
                    holder_machine_id: Some(holder_machine_id.to_owned()),
                    lease_seq: fence,
                    acquired_at_ms: Some(acquired_at_ms),
                    expires_at_ms: Some(expires_at_ms),
                    active: true,
                })
            }
            Response::StaleFence { current } => {
                if let Some(c) = current {
                    self.record_highest_fence(connection_id, c);
                }
                Err(LeaseError::StaleFence {
                    expected: lease_seq,
                    current: current.or_else(|| self.highest_fence(connection_id)),
                })
            }
            other => Err(LeaseError::Backend(format!(
                "unexpected control response to LeaseRenew: {other:?}"
            ))),
        }
    }

    /// Releases a lease held by `holder_machine_id` at `lease_seq`.
    ///
    /// The highest seen `lease_seq` is retained so the released token can never pass fencing again
    /// and subsequent acquisitions receive a strictly higher token.
    pub fn release(
        &self,
        connection_id: &str,
        holder_machine_id: &str,
        lease_seq: u64,
        now_ms: u64,
    ) -> Result<(), LeaseError> {
        let key = slack_socket_lease_key(connection_id);
        let resp = self.backend.apply_command(
            now_ms,
            Command::LeaseRelease {
                key,
                holder: holder_machine_id.to_owned(),
                fence: lease_seq,
            },
        )?;
        match resp {
            Response::LeaseReleased => {
                self.record_highest_fence(connection_id, lease_seq);
                Ok(())
            }
            Response::StaleFence { current } => {
                if let Some(c) = current {
                    self.record_highest_fence(connection_id, c);
                }
                Err(LeaseError::StaleFence {
                    expected: lease_seq,
                    current,
                })
            }
            other => Err(LeaseError::Backend(format!(
                "unexpected control response to LeaseRelease: {other:?}"
            ))),
        }
    }

    /// Strict monotonic fencing verification for inbound events and outbound replies.
    ///
    /// Rejects stale `lease_seq < highest_seen`, wrong holder, missing/released lease, or expired
    /// lease at `now_ms.max(control_clock_ms)`.
    pub fn verify_fence(
        &self,
        connection_id: &str,
        holder_machine_id: &str,
        lease_seq: u64,
        now_ms: u64,
    ) -> Result<(), LeaseError> {
        if lease_seq == 0 {
            return Err(LeaseError::StaleFence {
                expected: lease_seq,
                current: self.highest_fence(connection_id),
            });
        }
        if let Some(highest) = self.highest_fence(connection_id)
            && lease_seq < highest
        {
            return Err(LeaseError::StaleFence {
                expected: lease_seq,
                current: Some(highest),
            });
        }

        let key = slack_socket_lease_key(connection_id);
        let Some(lease) = self.backend.current_lease(&key)? else {
            return Err(match self.highest_fence(connection_id) {
                Some(highest) => LeaseError::StaleFence {
                    expected: lease_seq,
                    current: Some(highest),
                },
                None => LeaseError::NotHeld,
            });
        };

        self.record_highest_fence(connection_id, lease.fence);
        if lease.fence != lease_seq {
            return Err(LeaseError::StaleFence {
                expected: lease_seq,
                current: Some(lease.fence),
            });
        }
        if lease.holder != holder_machine_id {
            return Err(LeaseError::WrongHolder {
                expected: holder_machine_id.to_owned(),
                actual: lease.holder,
            });
        }
        let effective_now = self.backend.clock_ms()?.max(now_ms);
        if effective_now >= lease.expires_at_ms {
            return Err(LeaseError::Expired {
                lease_seq,
                expires_at_ms: lease.expires_at_ms,
                now_ms: effective_now,
            });
        }
        Ok(())
    }

    /// Returns the current lease snapshot for `connection_id`, if any lease exists or was seen.
    pub fn state(
        &self,
        connection_id: &str,
        now_ms: u64,
    ) -> Result<Option<SlackLeaseState>, LeaseError> {
        let key = slack_socket_lease_key(connection_id);
        let clock = self.backend.clock_ms()?;
        let effective_now = clock.max(now_ms);
        if let Some(lease) = self.backend.current_lease(&key)? {
            self.record_highest_fence(connection_id, lease.fence);
            let acquired_at_ms = self
                .acquired_at
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .get(&(connection_id.to_owned(), lease.fence))
                .copied();
            return Ok(Some(SlackLeaseState {
                connection_id: connection_id.to_owned(),
                lease_key: key,
                holder_machine_id: Some(lease.holder),
                lease_seq: lease.fence,
                acquired_at_ms,
                expires_at_ms: Some(lease.expires_at_ms),
                active: effective_now < lease.expires_at_ms,
            }));
        }

        if let Some(highest) = self.highest_fence(connection_id) {
            return Ok(Some(SlackLeaseState {
                connection_id: connection_id.to_owned(),
                lease_key: key,
                holder_machine_id: None,
                lease_seq: highest,
                acquired_at_ms: None,
                expires_at_ms: None,
                active: false,
            }));
        }
        Ok(None)
    }

    /// Highest monotonic fence token observed for `connection_id`.
    pub fn highest_fence(&self, connection_id: &str) -> Option<u64> {
        self.highest_seen_fence
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(connection_id)
            .copied()
    }

    fn record_highest_fence(&self, connection_id: &str, fence: u64) {
        let mut map = self
            .highest_seen_fence
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let entry = map.entry(connection_id.to_owned()).or_insert(0);
        if fence > *entry {
            *entry = fence;
        }
    }
}
