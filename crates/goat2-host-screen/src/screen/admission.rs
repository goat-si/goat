//! A caller's live grant, read by the browser that holds a tab at the moment an op would leave this
//! host (the desktop relay's socket writer, the headless browser after its tab lock). A person's
//! live-view close of a tab (`live_view_close_tab`) runs its send inside [Admission::scope]: a phone
//! that lost its pairing or scope, or a peer that lost its grant, after the close was queued never
//! gets it written, while a close a browser already admitted runs to its end (its cleanup included).
//! Outside a scope (agents, every other op) nothing changes.

use std::future::Future;
use std::sync::Arc;

tokio::task_local! { static GRANT: Admission; }

/// A live check of the caller's grant.
#[derive(Clone)]
pub struct Admission(Arc<dyn Fn() -> bool + Send + Sync>);

impl std::fmt::Debug for Admission {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Admission")
    }
}

impl Admission {
    pub fn new(check: Arc<dyn Fn() -> bool + Send + Sync>) -> Self {
        Self(check)
    }

    /// Whether the caller may still act.
    pub fn allows(&self) -> bool {
        (self.0)()
    }

    /// Runs `fut` with this grant readable through [current] and [admitted].
    pub async fn scope<F: Future>(self, fut: F) -> F::Output {
        GRANT.scope(self, fut).await
    }
}

/// Runs `fut` as this host's own work, outside any caller's grant: a policy teardown a caller's
/// request happened to trigger (an older desktop that cannot enforce a new browser policy loses its
/// agent tabs) is never refused because that caller lost its grant.
pub async fn host_owned<F: Future>(fut: F) -> F::Output {
    GRANT.scope(Admission(Arc::new(|| true)), fut).await
}

/// The grant of the caller the current task works for, if any.
pub fn current() -> Option<Admission> {
    GRANT.try_with(Clone::clone).ok()
}

/// False only inside a scope whose caller's grant has ended.
pub fn admitted() -> bool {
    GRANT.try_with(Admission::allows).unwrap_or(true)
}
