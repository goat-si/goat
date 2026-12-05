//! Whether the device or person that sent a UI command may still act, read again right before an effect leaves this
//! host (GOAT 1 #3148, P1-03.4). A phone's frame is checked when it arrives, but a message to a thread on another
//! machine is sent only after the peer dial and its attachment upload, which can take seconds: a phone removed
//! meanwhile must not get its message through. The ws layer runs a phone's command inside [CallerAuthority::scope];
//! code about to send asks [still_allowed]. Outside a scope (the desktop UI, MCP, tests) nothing changes.

use std::future::Future;
use std::sync::Arc;

tokio::task_local! { static ACTIVE: CallerAuthority; }

/// A live check of the caller's authority (a phone still listed and its Pen session still up).
#[derive(Clone)]
pub struct CallerAuthority(Arc<dyn Fn() -> bool + Send + Sync>);

impl CallerAuthority {
    pub fn new(check: impl Fn() -> bool + Send + Sync + 'static) -> Self {
        Self(Arc::new(check))
    }

    /// Runs `fut` with this caller's authority readable through [still_allowed].
    pub async fn scope<F: Future>(self, fut: F) -> F::Output {
        ACTIVE.scope(self, fut).await
    }
}

/// False only when the current command runs for a caller whose authority has ended since it was admitted.
pub fn still_allowed() -> bool {
    ACTIVE.try_with(|authority| (authority.0)()).unwrap_or(true)
}
