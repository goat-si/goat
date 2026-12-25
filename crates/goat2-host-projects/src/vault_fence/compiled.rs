//! Profiles that the launcher compiled for starts that come later.
//!
//! macOS compiles the text of a profile for every program that starts behind it, which takes longer than most calls of git. So
//! this fence lets the launcher compile the profile of a policy once, in the background, and sends it along from then on.
//! A start never waits for that. The launcher uses a compiled profile only when it would compile the same one itself at that
//! moment, so an old one costs time and nothing else.
//!
//! Linux puts up its fence without such a text.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use goat2_engine_api::vault_fence::FenceStartError;
use goat2_sandbox::VaultFencePolicy;
use sha2::{Digest, Sha256};

use super::policy;

/// Asks a launcher for the compiled profile of a policy. In the product this is
/// [goat2_engine_api::vault_fence::compile_profile].
pub type Compile = Arc<dyn Fn(&Path, &[u8]) -> Result<Vec<u8>, FenceStartError> + Send + Sync>;

/// Policies that differ in more than their work folder: one for each private repository or managed repository in use.
const MOST: usize = 64;
/// How many are compiled at the same time.
const MOST_AT_ONCE: usize = 2;
/// After this time a profile that is still in use is compiled again. The disk may have changed so that the launcher needs
/// another one now, and only the launcher knows.
const FRESH: Duration = Duration::from_secs(60);

type Key = [u8; 32];

pub(super) struct CompiledProfiles {
    compile: Compile,
    entries: Mutex<HashMap<Key, Entry>>,
}

struct Entry {
    /// None while there is none, and after a failure.
    profile: Option<Arc<[u8]>>,
    /// When the last attempt began.
    begun: Instant,
    used: Instant,
    is_running: bool,
}

impl CompiledProfiles {
    pub(super) fn new(compile: Compile) -> Arc<Self> {
        Arc::new(Self {
            compile,
            entries: Mutex::default(),
        })
    }

    fn entries(&self) -> MutexGuard<'_, HashMap<Key, Entry>> {
        self.entries.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The compiled profile for a start with `policy`, when there is one. Otherwise one is made for later starts.
    pub(super) fn for_start(
        self: &Arc<Self>,
        launcher: &Path,
        policy: &VaultFencePolicy,
    ) -> Option<Arc<[u8]>> {
        if !cfg!(target_os = "macos") {
            return None;
        }
        // Work folders are no part of a profile. They only decide whether the launcher refuses, which it does in any case.
        let shared = VaultFencePolicy {
            workspaces: Vec::new(),
            ..policy.clone()
        };
        let bytes = policy::to_bytes(&shared).ok()?;
        let key: Key = Sha256::digest(&bytes).into();
        let (profile, is_due) = self.look_up(key, Instant::now());
        if is_due {
            self.compile_in_the_background(launcher, bytes, key);
        }
        profile
    }

    /// What there is for `key`, and whether the caller has to compile it now.
    fn look_up(&self, key: Key, now: Instant) -> (Option<Arc<[u8]>>, bool) {
        let mut entries = self.entries();
        let is_free = entries.values().filter(|entry| entry.is_running).count() < MOST_AT_ONCE;
        if let Some(entry) = entries.get_mut(&key) {
            entry.used = now;
            let is_due = is_free && !entry.is_running && now.duration_since(entry.begun) >= FRESH;
            if is_due {
                entry.begun = now;
                entry.is_running = true;
            }
            return (entry.profile.clone(), is_due);
        }
        if !is_free {
            return (None, false);
        }
        if entries.len() >= MOST {
            let oldest = (entries.iter())
                .filter(|(_, entry)| !entry.is_running)
                .min_by_key(|(_, entry)| entry.used)
                .map(|(key, _)| *key);
            if let Some(oldest) = oldest {
                entries.remove(&oldest);
            }
        }
        let entry = Entry {
            profile: None,
            begun: now,
            used: now,
            is_running: true,
        };
        entries.insert(key, entry);
        (None, true)
    }

    fn compile_in_the_background(self: &Arc<Self>, launcher: &Path, policy: Vec<u8>, key: Key) {
        let (all, launcher) = (self.clone(), launcher.to_path_buf());
        let work = move || {
            // Also when compiling panics.
            let mut done = Done {
                all: &all,
                key,
                profile: None,
            };
            match (all.compile)(&launcher, &policy) {
                Ok(profile) => done.profile = Some(profile.into()),
                Err(error) => tracing::debug!(
                    reason = error.failure.code(),
                    detail = error.detail(),
                    "the launcher gave no compiled profile"
                ),
            }
        };
        let started = std::thread::Builder::new()
            .name("fence-profile".to_owned())
            .spawn(work);
        if started.is_err()
            && let Some(entry) = self.entries().get_mut(&key)
        {
            entry.is_running = false;
        }
    }

    #[cfg(all(test, unix))]
    pub(super) fn is_working(&self) -> bool {
        self.entries().values().any(|entry| entry.is_running)
    }
}

/// Enters what became of an attempt.
struct Done<'a> {
    all: &'a CompiledProfiles,
    key: Key,
    profile: Option<Arc<[u8]>>,
}

impl Drop for Done<'_> {
    fn drop(&mut self) {
        if let Some(entry) = self.all.entries().get_mut(&self.key) {
            entry.profile = self.profile.take();
            entry.is_running = false;
        }
    }
}

#[cfg(all(test, unix))]
#[path = "compiled_tests.rs"]
mod tests;
