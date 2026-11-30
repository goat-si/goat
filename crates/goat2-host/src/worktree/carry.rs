//! Materialize a published snapshot into a newly created worktree.

pub(crate) mod capture;
pub(crate) mod materialize;

use std::path::Path;

use super::git::{Git, GitCommandError, LineSink};

#[cfg(test)]
static FAIL_DESTINATIONS: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashSet<std::path::PathBuf>>,
> = std::sync::LazyLock::new(Default::default);

#[cfg(test)]
pub(crate) fn fail_after_materialize(destination: &Path) {
    FAIL_DESTINATIONS
        .lock()
        .unwrap()
        .insert(destination.to_owned());
}

#[cfg(test)]
pub(crate) fn take_materialize_failure(destination: &Path) -> bool {
    FAIL_DESTINATIONS.lock().unwrap().remove(destination)
}

pub(crate) async fn carry_uncommitted(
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
    #[cfg(test)]
    {
        let pause = test_hooks::AFTER_MATERIALIZE
            .lock()
            .unwrap()
            .remove(destination);
        if let Some(pause) = pause {
            pause.ready.notify_one();
            pause.release.notified().await;
        }
    }
    #[cfg(test)]
    let result = if result.is_ok() && FAIL_DESTINATIONS.lock().unwrap().remove(destination) {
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

#[cfg(test)]
pub(crate) mod test_hooks {
    use std::{
        collections::HashMap,
        path::PathBuf,
        sync::{Arc, LazyLock, Mutex},
    };
    pub(crate) struct Pause {
        pub ready: tokio::sync::Notify,
        pub release: tokio::sync::Notify,
    }
    pub(crate) static AFTER_MATERIALIZE: LazyLock<Mutex<HashMap<PathBuf, Arc<Pause>>>> =
        LazyLock::new(Default::default);
}
