//! Materialize a published snapshot into a newly created worktree.

pub mod capture;
pub mod materialize;
pub mod pack_handoff;
pub mod teleport;

use std::path::Path;

use super::git::{Git, GitCommandError, LineSink};

#[cfg(any(test, feature = "test-support"))]
static FAIL_DESTINATIONS: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashSet<std::path::PathBuf>>,
> = std::sync::LazyLock::new(Default::default);

#[cfg(any(test, feature = "test-support"))]
pub fn fail_after_materialize(destination: &Path) {
    FAIL_DESTINATIONS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert(destination.to_owned());
}

#[cfg(any(test, feature = "test-support"))]
pub fn take_materialize_failure(destination: &Path) -> bool {
    FAIL_DESTINATIONS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .remove(destination)
}

pub async fn carry_uncommitted(
    git: &Git,
    destination: &Path,
    ref_name: &str,
    expected_oid: &str,
    log: LineSink<'_>,
) -> Result<String, GitCommandError> {
    log("Materializing uncommitted changes.");
    let mut snapshot =
        capture::Snapshot::load_published(git, destination, ref_name, expected_oid).await?;
    snapshot.retain();
    let result = materialize::materialize_snapshot(git, destination, &snapshot).await;
    #[cfg(any(test, feature = "test-support"))]
    {
        let pause = test_hooks::AFTER_MATERIALIZE
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(destination);
        if let Some(pause) = pause {
            pause.ready.notify_one();
            pause.release.notified().await;
        }
    }
    #[cfg(any(test, feature = "test-support"))]
    let result = if result.is_ok()
        && FAIL_DESTINATIONS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(destination)
    {
        Err(GitCommandError::new(
            "carry snapshot",
            destination,
            super::git::GitFailureReason::InvalidInput,
            "Injected carry failure",
        ))
    } else {
        result
    };
    if let Err(error) = result {
        // The saved launch owns the ref until a retry can materialize it.
        snapshot.into_published();
        return Err(error);
    }
    let oid = snapshot.commit_oid.clone();
    snapshot.into_published();
    log("Uncommitted changes carried.");
    Ok(oid)
}

#[cfg(any(test, feature = "test-support"))]
pub mod test_hooks {
    use std::{
        collections::HashMap,
        path::PathBuf,
        sync::{Arc, LazyLock, Mutex},
    };
    pub struct Pause {
        pub ready: tokio::sync::Notify,
        pub release: tokio::sync::Notify,
    }
    pub static AFTER_MATERIALIZE: LazyLock<Mutex<HashMap<PathBuf, Arc<Pause>>>> =
        LazyLock::new(Default::default);
}
