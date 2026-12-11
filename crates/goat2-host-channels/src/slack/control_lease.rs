//! Replicated Slack Socket Mode lease fencing on the mesh's control record.
//!
//! [`ControlNodeLeaseBackend`] runs every `slack.socket/<connectionId>` lease command through a
//! [`ControlNode`]: a follower forwards it to the leader, the leader commits it on a majority, and a
//! grant's fence comes from the record's token. Two machines never both hold one connection, and a
//! fence issued on one machine is checked the same way on every other.
//!
//! Fences are `floor + record token`. The floor is one record-wide value
//! (`desired["slack.socket.fence-floor"]`) that only grows: each machine raises it to the highest
//! fence its own Slack outbox ever stored ([`SlackLeaseBackend::seed_min_fence`], called when the
//! manager opens), so a fence issued here is above every fence that machine saw before, from the
//! in-memory backend or from an earlier record (a new Home, or a split promotion whose tokens repeat
//! another lineage's numbers). Until the floor is in the record every command fails. Raising the floor
//! makes the fences of live leases stale: their holders acquire again (fail closed).
//!
//! The backend is bound to the record lineage it was opened on: every command names that lineage
//! (`propose_from_or_forward`) and every read checks it, so after a new Home it refuses everything
//! and the host opens the Slack manager again on the new record.
//!
//! Reads are confirmed: [`SlackLeaseBackend::current_lease`] and [`SlackLeaseBackend::clock_ms`]
//! first commit a [`Command::FenceCheck`] through the leader and wait until this replica applied it,
//! so a lagging follower never answers from an older copy. The record stamps entries with the
//! leader's clock; the caller's `now_ms` does not move lease expiry.
//!
//! The trait is synchronous: each call blocks its thread until the record answers or the timeout
//! passes ([`LeaseError::Backend`], e.g. no majority). On a multi-thread tokio runtime it parks the
//! worker with `block_in_place`; on a current-thread runtime it refuses, because blocking the only
//! worker would stall the record's own tasks.

use std::future::Future;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use goat2_control::ControlNode;
use goat2_control::state::{Command, ControlState, Lease, LineageId, Response};
use tokio::runtime::{Handle, RuntimeFlavor};

use super::lease::{LeaseError, SlackLeaseBackend};

/// How long one lease command or confirmed read waits for the control record.
pub const DEFAULT_CONTROL_LEASE_TIMEOUT: Duration = Duration::from_secs(5);

/// The record-wide fence floor (decimal `u64`), raised by every machine's Slack manager.
pub const SLACK_FENCE_FLOOR_KEY: &str = "slack.socket.fence-floor";

/// The key of the read barrier's [`Command::FenceCheck`]: never a lease, so the check changes nothing.
const READ_BARRIER_KEY: &str = "slack.socket.read-barrier";

/// Multi-node [`SlackLeaseBackend`] on a running [`ControlNode`].
pub struct ControlNodeLeaseBackend {
    node: Arc<ControlNode>,
    lineage: LineageId,
    rt: Handle,
    timeout: Duration,
    /// The highest floor this machine asked for; each command first makes sure the record has it.
    wanted_floor: AtomicU64,
}

fn floor_of(state: &ControlState) -> u64 {
    state
        .desired
        .get(SLACK_FENCE_FLOOR_KEY)
        .and_then(|d| d.spec_json.parse().ok())
        .unwrap_or(0)
}

fn backend_error(what: &str, err: impl std::fmt::Display) -> LeaseError {
    LeaseError::Backend(format!("{what}: {err}"))
}

fn external(floor: u64, token: u64) -> Result<u64, LeaseError> {
    floor
        .checked_add(token)
        .ok_or_else(|| LeaseError::Backend("slack lease fence overflows u64".into()))
}

/// A fence the coordinator holds, as the record's token: 0 (never a token) below the floor.
fn record_token(floor: u64, fence: u64) -> u64 {
    fence.saturating_sub(floor)
}

impl ControlNodeLeaseBackend {
    /// A backend on `node`, bound to its current lineage. Call it inside the tokio runtime that
    /// runs `node`.
    pub fn new(node: Arc<ControlNode>) -> Self {
        Self::with_timeout(node, DEFAULT_CONTROL_LEASE_TIMEOUT)
    }

    /// [`Self::new`] with its own bound on each command and confirmed read.
    pub fn with_timeout(node: Arc<ControlNode>, timeout: Duration) -> Self {
        Self {
            lineage: node.lineage().clone(),
            node,
            rt: Handle::current(),
            timeout,
            wanted_floor: AtomicU64::new(0),
        }
    }

    /// Runs `fut` on the node's runtime from synchronous code, bounded by the timeout.
    fn block_on<T>(
        &self,
        what: &str,
        fut: impl Future<Output = Result<T, LeaseError>>,
    ) -> Result<T, LeaseError> {
        let timeout = self.timeout;
        let bounded = async move { tokio::time::timeout(timeout, fut).await };
        let answered = match Handle::try_current() {
            Err(_) => self.rt.block_on(bounded),
            Ok(current) if current.runtime_flavor() == RuntimeFlavor::MultiThread => {
                tokio::task::block_in_place(|| self.rt.block_on(bounded))
            }
            Ok(_) => {
                return Err(LeaseError::Backend(format!(
                    "{what}: the control record lease backend needs a multi-thread tokio runtime"
                )));
            }
        };
        answered.unwrap_or_else(|_| {
            Err(LeaseError::Backend(format!(
                "{what}: the control record did not answer within {timeout:?}"
            )))
        })
    }

    /// Commits `cmd` through the leader under this backend's lineage.
    async fn propose(&self, cmd: Command) -> Result<(u64, Response), LeaseError> {
        let (index, response) = self
            .node
            .propose_from_or_forward(self.lineage.clone(), cmd)
            .await
            .map_err(|e| backend_error("control record", e))?;
        if let Response::OtherLineage { current, .. } = &response {
            return Err(LeaseError::Backend(format!(
                "the control record is now lineage {current:?}; open the Slack manager on it again"
            )));
        }
        Ok((index, response))
    }

    /// Reads this replica after it applied a check committed through the leader now.
    async fn confirmed_read<R>(&self, f: impl FnOnce(&ControlState) -> R) -> Result<R, LeaseError> {
        let barrier = Command::FenceCheck {
            key: READ_BARRIER_KEY.to_owned(),
            fence: 0,
            holder: None,
        };
        let (index, _) = self.propose(barrier).await?;
        self.node
            .raft()
            .wait(Some(self.timeout))
            .metrics(
                |m| m.last_applied.is_some_and(|l| l.index() >= index),
                "slack lease read barrier applied",
            )
            .await
            .map_err(|e| backend_error("read barrier not applied here", e))?;
        let lineage = &self.lineage;
        let (same, out) = self.node.read(|s| (&s.lineage == lineage, f(s))).await;
        if !same {
            return Err(LeaseError::Backend(
                "the control record changed lineage; open the Slack manager on it again".into(),
            ));
        }
        Ok(out)
    }

    /// The record's floor, raised first to what this machine asked for.
    async fn floor(&self) -> Result<u64, LeaseError> {
        let wanted = self.wanted_floor.load(Ordering::SeqCst);
        for _ in 0..5 {
            let (floor, generation) = self
                .confirmed_read(|s| {
                    (
                        floor_of(s),
                        s.desired.get(SLACK_FENCE_FLOOR_KEY).map(|d| d.generation),
                    )
                })
                .await?;
            if floor >= wanted {
                return Ok(floor);
            }
            let raise = Command::DesiredSet {
                key: SLACK_FENCE_FLOOR_KEY.to_owned(),
                spec_json: wanted.to_string(),
                expected: generation,
            };
            match self.propose(raise).await? {
                (_, Response::Desired { .. }) => return Ok(wanted),
                (_, Response::DesiredConflict { .. }) => continue,
                (_, other) => {
                    return Err(LeaseError::Backend(format!(
                        "slack fence floor not raised: {other:?}"
                    )));
                }
            }
        }
        Err(LeaseError::Backend(
            "slack fence floor kept changing; try again".into(),
        ))
    }
}

impl SlackLeaseBackend for ControlNodeLeaseBackend {
    fn apply_command(&self, _now_ms: u64, cmd: Command) -> Result<Response, LeaseError> {
        self.block_on("lease command", async {
            let floor = self.floor().await?;
            let cmd = match cmd {
                Command::LeaseRenew {
                    key,
                    holder,
                    fence,
                    ttl_ms,
                } => Command::LeaseRenew {
                    key,
                    holder,
                    fence: record_token(floor, fence),
                    ttl_ms,
                },
                Command::LeaseRelease { key, holder, fence } => Command::LeaseRelease {
                    key,
                    holder,
                    fence: record_token(floor, fence),
                },
                Command::FenceCheck { key, fence, holder } => Command::FenceCheck {
                    key,
                    fence: record_token(floor, fence),
                    holder,
                },
                other => other,
            };
            let (_, response) = self.propose(cmd).await?;
            Ok(match response {
                Response::LeaseGranted {
                    fence,
                    expires_at_ms,
                } => Response::LeaseGranted {
                    fence: external(floor, fence)?,
                    expires_at_ms,
                },
                Response::LeaseHeld {
                    holder,
                    fence,
                    expires_at_ms,
                } => Response::LeaseHeld {
                    holder,
                    fence: external(floor, fence)?,
                    expires_at_ms,
                },
                Response::StaleFence { current } => Response::StaleFence {
                    current: current.map(|t| external(floor, t)).transpose()?,
                },
                other => other,
            })
        })
    }

    fn current_lease(&self, key: &str) -> Result<Option<Lease>, LeaseError> {
        self.block_on("lease read", async {
            let floor = self.floor().await?;
            let lease = self
                .confirmed_read(|state| state.leases.get(key).cloned())
                .await?;
            lease
                .map(|mut lease| {
                    lease.fence = external(floor, lease.fence)?;
                    Ok(lease)
                })
                .transpose()
        })
    }

    fn clock_ms(&self) -> Result<u64, LeaseError> {
        self.block_on("clock read", self.confirmed_read(|state| state.clock_ms))
    }

    /// Asks for a record-wide floor of at least `min_fence`; written now when the record answers,
    /// else before the next command (which fails until it is in).
    fn seed_min_fence(&self, min_fence: u64) {
        self.wanted_floor.fetch_max(min_fence, Ordering::SeqCst);
        if let Err(err) = self.block_on("fence floor", self.floor()) {
            tracing::warn!(target: "goat2_host_channels::slack", %err, "slack fence floor not in the control record yet");
        }
    }
}
