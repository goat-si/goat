//! The run a tab claim is made for, read by the desktop relay under the lock that numbers its requests.
//!
//! A claim borrows a tab the person opened and lasts until its run ends. A cell of a run that just ended can
//! still be on its way to the relay, so a claim says which run it is for, and the relay refuses one whose run
//! has finished. A claim made outside a run is refused as well: nothing would ever give the tab back.

use std::future::Future;

tokio::task_local! { static RUN: String; }

/// Runs `fut` for this run.
pub async fn scope<F: Future>(run_id: &str, fut: F) -> F::Output {
    RUN.scope(run_id.to_owned(), fut).await
}

/// The run the current task claims for, if any.
pub(crate) fn current() -> Option<String> {
    RUN.try_with(Clone::clone)
        .ok()
        .filter(|run| !run.is_empty())
}
