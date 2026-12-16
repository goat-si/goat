//! A fallback applies only to the same launch context and unchanged installations.
//! Bound its lifetime too: an optional package can be repaired without touching the shim.
use super::{Launch, Path, PathBuf, VecDeque, alternatives, bare, identity};
use std::collections::hash_map::RandomState;
use std::hash::BuildHasher;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

const LIMIT: usize = 64;
const RECHECK_AFTER: Duration = Duration::from_secs(60);
static CACHE: Mutex<VecDeque<Preference>> = Mutex::new(VecDeque::new());
static SALT: LazyLock<RandomState> = LazyLock::new(RandomState::new);

#[derive(Clone)]
struct Preference {
    context: u64,
    files: u64,
    path: PathBuf,
    recorded: Instant,
}

// Like engine-api's version cache, never retain credentials or arguments.
fn context(launch: &Launch) -> u64 {
    SALT.hash_one((
        &launch.program,
        launch.child_path(),
        &launch.cwd,
        &launch.args,
        &launch.env_set,
        &launch.env_remove,
        &launch.env_remove_prefixes,
    ))
}

fn fingerprint(launch: &Launch, selected: &Path) -> Option<u64> {
    let paths = alternatives(launch);
    if !paths.iter().any(|path| path == selected) {
        return None;
    }
    let mut files = Vec::new();
    for path in paths {
        let metadata = path.metadata().ok()?;
        #[cfg(unix)]
        let id = {
            use std::os::unix::fs::MetadataExt;
            (
                metadata.dev(),
                metadata.ino(),
                metadata.ctime(),
                metadata.ctime_nsec(),
            )
        };
        #[cfg(not(unix))]
        let id = metadata.created().ok();
        files.push((
            identity(&path),
            path,
            metadata.modified().ok()?,
            metadata.len(),
            id,
        ));
    }
    Some(SALT.hash_one(files))
}

pub(super) fn forget(launch: &Launch, path: &Path) {
    let context = context(launch);
    CACHE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .retain(|entry| entry.context != context || entry.path != path);
}

pub(super) fn remember(launch: &Launch, path: &Path) {
    let Some(files) = fingerprint(launch, path) else {
        return;
    };
    let context = context(launch);
    let mut cache = CACHE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    cache.retain(|entry| entry.context != context);
    if cache.len() >= LIMIT {
        cache.pop_front();
    }
    cache.push_back(Preference {
        context,
        files,
        path: path.to_owned(),
        recorded: Instant::now(),
    });
}

pub(crate) fn preferred(launch: &Launch) -> Option<PathBuf> {
    if !bare(&launch.program) {
        return None;
    }
    let context = context(launch);
    let hit = CACHE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .iter()
        .find(|entry| entry.context == context)?
        .clone();
    // Revalidate PATH and the npm shim outside the lock. Never use a stale install.
    if hit.recorded.elapsed() < RECHECK_AFTER && fingerprint(launch, &hit.path) == Some(hit.files) {
        Some(hit.path)
    } else {
        forget(launch, &hit.path);
        None
    }
}
