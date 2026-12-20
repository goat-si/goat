//! Whether the device or person that sent a UI command may still act, read again right before an effect leaves this
//! host (GOAT 1 #3148, P1-03.4). A phone's frame is checked when it arrives, but a message to a thread on another
//! machine is sent only after the peer dial and its attachment upload, which can take seconds: a phone removed
//! meanwhile must not get its message through. The ws layer runs a phone's command inside [CallerAuthority::scope];
//! code about to send asks [still_allowed]. Outside a scope (the desktop UI, MCP, tests) nothing changes.

use std::future::Future;
use std::sync::Arc;

tokio::task_local! { static ACTIVE: CallerAuthority; }

/// Where the call was made. Remote callers cannot log this machine out, unbind it, or switch its account.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CallerOrigin {
    Local,
    Remote,
}

tokio::task_local! { static ORIGIN: CallerOrigin; }

/// The caller's origin. Outside a scope this is local, which is the desktop UI.
pub fn origin() -> CallerOrigin {
    ORIGIN.try_with(|o| *o).unwrap_or(CallerOrigin::Local)
}

/// Runs `fut` as a caller of `origin`.
pub async fn with_origin<F: Future>(origin: CallerOrigin, fut: F) -> F::Output {
    ORIGIN.scope(origin, fut).await
}

/// A live check of the caller's authority (a phone still listed and its Pen session still up).
#[derive(Clone)]
pub struct CallerAuthority(Arc<dyn Fn() -> bool + Send + Sync>);

impl CallerAuthority {
    pub fn new(check: impl Fn() -> bool + Send + Sync + 'static) -> Self {
        Self(Arc::new(check))
    }

    /// Evaluates this authority directly without entering the task-local scope (safe to call from
    /// inside an inner [Self::scope] closure that chains an outer [current] authority).
    pub fn is_allowed(&self) -> bool {
        (self.0)()
    }

    /// Runs `fut` with this caller's authority readable through [still_allowed].
    pub async fn scope<F: Future>(self, fut: F) -> F::Output {
        ACTIVE.scope(self, fut).await
    }

    /// Runs `f` (code that spawns the caller's work with [spawn]) with this authority readable.
    pub fn sync_scope<R>(self, f: impl FnOnce() -> R) -> R {
        ACTIVE.sync_scope(self, f)
    }
}

/// The authority of the caller the current task works for, if any.
pub fn current() -> Option<CallerAuthority> {
    ACTIVE.try_with(Clone::clone).ok()
}

/// `tokio::spawn` that keeps the current caller's authority readable in the spawned task (a task-local does not
/// cross `tokio::spawn` by itself).
pub fn spawn<F>(fut: F) -> tokio::task::JoinHandle<F::Output>
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    match current() {
        Some(authority) => tokio::spawn(async move { authority.scope(fut).await }),
        None => tokio::spawn(fut),
    }
}

/// False only when the current command runs for a caller whose authority has ended since it was admitted.
pub fn still_allowed() -> bool {
    ACTIVE.try_with(|authority| (authority.0)()).unwrap_or(true)
}

/// A settings RPC can outlive its socket. Pin both channel grants and the membership
/// revision so revoking then restoring access cannot revive an old operation.
pub async fn peer_channel<T>(
    access: &Arc<goat2_host_peer::access::PeerAccess>,
    node: &str,
    action: impl Future<Output = Result<T, crate::api::CommandError>>,
) -> Result<T, crate::api::CommandError> {
    use goat2_host_peer::peer::PeerCapability::{ControlThreads, ManageSettings};
    let access = access.clone();
    let changes = access.subscribe_members();
    let node = node.to_owned();
    let outer = current();
    let grant = CallerAuthority::new(move || {
        outer.as_ref().is_none_or(|caller| (caller.0)())
            && matches!(changes.has_changed(), Ok(false))
            && access.peer_may(&node, ManageSettings)
            && access.peer_may(&node, ControlThreads)
    });
    grant
        .scope(async {
            if !still_allowed() {
                return Err(channel_denied());
            }
            let reply = action.await;
            if !still_allowed() {
                return Err(channel_denied());
            }
            reply
        })
        .await
}

fn channel_denied() -> crate::api::CommandError {
    crate::api::command_error(crate::api::Reason::NotAllowed, "Channel access ended")
}

/// Check before starting and each time the channel operation resumes after a wait.
/// Keep the outer Hub writer alive to finish any revision it already admitted.
pub async fn channel_operation<T>(
    action: impl Future<Output = Result<T, crate::api::CommandError>>,
) -> Result<T, crate::api::CommandError> {
    let mut action = std::pin::pin!(action);
    std::future::poll_fn(|cx| {
        if !still_allowed() {
            return std::task::Poll::Ready(Err(channel_denied()));
        }
        action.as_mut().poll(cx)
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_reauthorized_peer_cannot_receive_an_old_channel_reply() {
        let access = goat2_host_peer::access::PeerAccess::new("hub");
        access.set_members(["secondary".to_owned()].into_iter().collect());
        let result = peer_channel(&access, "secondary", async {
            assert!(still_allowed());
            access.revoke_member("secondary");
            access.clear_revocation("secondary");
            Ok(())
        })
        .await;
        assert_eq!(result.unwrap_err().reason, "not_allowed");
    }

    #[tokio::test]
    async fn the_callers_authority_follows_its_spawned_work() {
        assert!(
            still_allowed(),
            "outside a caller's work nothing is refused"
        );
        let denied = CallerAuthority::new(|| false);
        // Through sync_scope + spawn (the panel and settings writes) and through scope.
        let handle = denied
            .clone()
            .sync_scope(|| spawn(async { still_allowed() }));
        assert!(!handle.await.unwrap());
        assert!(!denied.clone().scope(async { still_allowed() }).await);
        // A plain tokio::spawn does not carry it, which is why the writes use [spawn].
        let plain = denied.sync_scope(|| tokio::spawn(async { still_allowed() }));
        assert!(plain.await.unwrap());
        // It is read live: an authority that ends is seen at the next read.
        let ended = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let probe = ended.clone();
        let live = CallerAuthority::new(move || !probe.load(std::sync::atomic::Ordering::SeqCst));
        live.scope(async {
            assert!(still_allowed());
            ended.store(true, std::sync::atomic::Ordering::SeqCst);
            assert!(!still_allowed());
        })
        .await;
    }
}
