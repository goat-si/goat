//! What the pool dials and how: the target of a request, the fence of a dial and the dialer it runs on.

use super::*;

/// A byte stream the pool can run HTTP/1.1 on (a Pen service stream).
pub trait PoolIo: AsyncRead + AsyncWrite + Send + Unpin + 'static {}

impl<T: AsyncRead + AsyncWrite + Send + Unpin + 'static> PoolIo for T {}

/// Where a request goes.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct PoolTarget {
    /// The phone key's noise public key (base64url).
    pub phone_key: String,
    pub node_id: String,
    /// The node's noise public key (base64url).
    pub node_noise_pub: String,
    pub service: String,
}

impl std::fmt::Debug for PoolTarget {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PoolTarget")
            .field("node_id", &self.node_id)
            .field("service", &self.service)
            .finish_non_exhaustive()
    }
}

impl PoolTarget {
    pub(super) fn key(&self) -> String {
        format!(
            "{}|{}|{}|{}",
            self.phone_key, self.node_id, self.node_noise_pub, self.service
        )
    }

    pub(super) fn node_prefix(phone_key: &str, node_id: &str) -> String {
        format!("{phone_key}|{node_id}|")
    }
}

/// A dial's cancellation: the pool's (eviction, sweep, the waiting requests gave up) or its owner's retirement.
#[derive(Clone, Debug)]
pub struct DialFence {
    cancel: Cancel,
    owner: Option<OwnerFence>,
}

impl DialFence {
    pub fn new(cancel: Cancel, owner: Option<OwnerFence>) -> Self {
        Self { cancel, owner }
    }

    /// True once the dial must stop. One atomic load each; call it right before the network and right before the
    /// handshake's confirmation.
    pub fn is_canceled(&self) -> bool {
        self.cancel.is_canceled() || self.is_retired()
    }

    /// True once the dial's owner generation was retired.
    pub fn is_retired(&self) -> bool {
        self.owner.as_ref().is_some_and(|o| !o.is_current())
    }

    /// Resolves on the pool's cancellation (a sweep cancels it too).
    pub async fn canceled(&self) {
        self.cancel.canceled().await
    }

    /// The pool's cancellation of this dial. A dialer that hands a flag to code it does not own makes a child of it
    /// ([Cancel::child]), so the pool's cancel reaches that flag synchronously.
    pub fn cancel(&self) -> &Cancel {
        &self.cancel
    }

    /// The owner generation the dial is made for (none for untagged work).
    pub fn owner(&self) -> Option<&OwnerFence> {
        self.owner.as_ref()
    }
}

/// Opens one Pen service stream for the pool. See the docs of the parent module for the fence contract.
pub trait PoolDialer: Send + Sync + 'static {
    fn dial(
        &self,
        target: PoolTarget,
        fence: DialFence,
    ) -> BoxFuture<'static, Result<Box<dyn PoolIo>, PoolError>>;
}
