//! Replicated Slack Socket Mode lease fencing on the mesh's control record.
//!
//! [`ControlNodeLeaseBackend`] runs every `slack.socket/<connectionId>` lease command through a
//! [`ControlNode`]: a follower forwards it to the leader (`propose_or_forward`), the leader commits
//! it on a majority, and a grant's fence is the record's token. Two machines never both hold one
//! connection, and a fence issued on one machine is checked the same way on every other.
//!
//! Reads are confirmed: [`SlackLeaseBackend::current_lease`] and [`SlackLeaseBackend::clock_ms`]
//! first commit a [`Command::FenceCheck`] through the leader and wait until this replica applied
//! it, so a lagging follower never answers from an older copy (a fence the leader already replaced
//! stays refused everywhere). Fences are durable record tokens: a restart needs no seeded floor, so
//! `seed_min_fence` keeps the trait's no-op. The record stamps entries with the leader's clock;
//! the caller's `now_ms` does not move lease expiry.
//!
//! The trait is synchronous: each call blocks its thread until the record answers or the timeout
//! passes ([`LeaseError::Backend`], e.g. no majority). On a multi-thread tokio runtime it parks the
//! worker with `block_in_place`; on a current-thread runtime it refuses, because blocking the only
//! worker would stall the record's own tasks.

use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use goat2_control::ControlNode;
use goat2_control::state::{Command, ControlState, Lease, Response};
use tokio::runtime::{Handle, RuntimeFlavor};

use super::lease::{LeaseError, SlackLeaseBackend};

/// How long one lease command or confirmed read waits for the control record.
pub const DEFAULT_CONTROL_LEASE_TIMEOUT: Duration = Duration::from_secs(5);

/// The key of the read barrier's [`Command::FenceCheck`]: never a lease, so the check changes nothing.
const READ_BARRIER_KEY: &str = "slack.socket.read-barrier";

/// Multi-node [`SlackLeaseBackend`] on a running [`ControlNode`].
pub struct ControlNodeLeaseBackend {
    node: Arc<ControlNode>,
    rt: Handle,
    timeout: Duration,
}

impl ControlNodeLeaseBackend {
    /// A backend on `node`. Call it inside the tokio runtime that runs `node`.
    pub fn new(node: Arc<ControlNode>) -> Self {
        Self::with_timeout(node, DEFAULT_CONTROL_LEASE_TIMEOUT)
    }

    /// [`Self::new`] with its own bound on each command and confirmed read.
    pub fn with_timeout(node: Arc<ControlNode>, timeout: Duration) -> Self {
        Self {
            node,
            rt: Handle::current(),
            timeout,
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

    /// Reads this replica after it applied a check committed through the leader now.
    async fn confirmed_read<R>(&self, f: impl FnOnce(&ControlState) -> R) -> Result<R, LeaseError> {
        let barrier = Command::FenceCheck {
            key: READ_BARRIER_KEY.to_owned(),
            fence: 0,
            holder: None,
        };
        let (index, _) = self
            .node
            .propose_or_forward(barrier)
            .await
            .map_err(|e| LeaseError::Backend(format!("read barrier: {e}")))?;
        self.node
            .raft()
            .wait(Some(self.timeout))
            .metrics(
                |m| m.last_applied.is_some_and(|l| l.index() >= index),
                "slack lease read barrier applied",
            )
            .await
            .map_err(|e| LeaseError::Backend(format!("read barrier not applied here: {e}")))?;
        Ok(self.node.read(f).await)
    }
}

impl SlackLeaseBackend for ControlNodeLeaseBackend {
    fn apply_command(&self, _now_ms: u64, cmd: Command) -> Result<Response, LeaseError> {
        self.block_on("lease command", async {
            self.node
                .propose_or_forward(cmd)
                .await
                .map(|(_, response)| response)
                .map_err(|e| LeaseError::Backend(e.to_string()))
        })
    }

    fn current_lease(&self, key: &str) -> Result<Option<Lease>, LeaseError> {
        self.block_on(
            "lease read",
            self.confirmed_read(|state| state.leases.get(key).cloned()),
        )
    }

    fn clock_ms(&self) -> Result<u64, LeaseError> {
        self.block_on("clock read", self.confirmed_read(|state| state.clock_ms))
    }
}
