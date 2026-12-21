//! Pure repository-key cache and folder probe helpers (moved from
//! `goat2-host-core::core::repository_keys`, host free).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use goat2_contracts::{CardCheckout, ThreadCard, WorkspaceStrategy};
use tokio::time::Instant;

use crate::projects::repository_identity::{
    repository_key_from_remote, resolve_main_checkout, resolve_repository_identity_probed,
};

/// Longest one folder's read may take (the existence check and three git calls).
pub const READ_TIMEOUT: Duration = Duration::from_secs(20);

/// The folder a card's repository key is read from: its workspace root, else its engine cwd.
pub fn folder_of(card: &ThreadCard) -> Option<&str> {
    card.workspace
        .as_ref()
        .map(|workspace| workspace.root.trim())
        .filter(|root| !root.is_empty())
        .or_else(|| Some(card.engine.cwd.trim()).filter(|cwd| !cwd.is_empty()))
}

struct Entry {
    key: Option<String>,
    checkout: Option<CardCheckout>,
    /// True when pre-seeded from a `WorkspaceStrategy` repo source before the bare cache exists.
    seeded: bool,
    /// When the folder may be read again.
    due: Instant,
}

/// The known repository key of each folder this host's cards work in.
#[derive(Default)]
pub struct RepositoryKeys {
    known: Mutex<HashMap<String, Entry>>,
}

impl RepositoryKeys {
    /// The card's repository key as known now.
    pub fn key_for(&self, card: &ThreadCard) -> Option<String> {
        self.key_of(folder_of(card)?)
    }

    pub fn checkout_for(&self, card: &ThreadCard) -> Option<CardCheckout> {
        self.checkout_of(folder_of(card)?)
    }

    pub fn checkout_of(&self, folder: &str) -> Option<CardCheckout> {
        self.known
            .lock()
            .expect("repository keys")
            .get(folder)
            .and_then(|entry| entry.checkout.clone())
    }

    pub fn key_of(&self, folder: &str) -> Option<String> {
        self.known
            .lock()
            .expect("repository keys")
            .get(folder)
            .and_then(|entry| entry.key.clone())
    }

    /// Pre-seeds a folder's canonical repository key and checkout from a `WorkspaceStrategy`
    /// carrying `githubRepo` / `repoUrl`, so the card joins its repository group immediately
    /// while the managed bare repository is still cloning.
    pub fn seed_from_workspace_strategy(
        &self,
        folder: &str,
        strategy: &WorkspaceStrategy,
        ttl: Duration,
    ) {
        let Ok(Some(https_url)) = strategy.repo_source_url() else {
            return;
        };
        let key = repository_key_from_remote(https_url.as_str());
        if key.is_empty() {
            return;
        }
        let mut known = self.known.lock().unwrap_or_else(|e| e.into_inner());
        if known.get(folder).is_some_and(|entry| entry.key.is_some()) {
            return;
        }
        known.insert(
            folder.to_owned(),
            Entry {
                key: Some(key),
                checkout: Some(CardCheckout {
                    main_root: Some(folder.to_owned()),
                }),
                seeded: true,
                due: Instant::now() + ttl,
            },
        );
    }

    /// Whether the folder has never been read or is due again.
    pub fn due(&self, folder: &str, now: Instant) -> bool {
        self.known
            .lock()
            .expect("repository keys")
            .get(folder)
            .is_none_or(|entry| entry.due <= now)
    }

    /// Marks a folder as being read, so cards that change meanwhile do not queue it again.
    pub fn hold(&self, folder: &str) {
        let due = Instant::now() + READ_TIMEOUT * 2;
        let mut known = self.known.lock().unwrap_or_else(|e| e.into_inner());
        known
            .entry(folder.to_owned())
            .and_modify(|entry| entry.due = due)
            .or_insert(Entry {
                key: None,
                checkout: None,
                seeded: false,
                due,
            });
    }

    /// Records a read; true when the key served for the folder changed.
    pub fn record(
        &self,
        folder: &str,
        key: Option<String>,
        checkout: Option<CardCheckout>,
        due: Instant,
    ) -> bool {
        let mut known = self.known.lock().unwrap_or_else(|e| e.into_inner());
        // While a bootstrapped bare repo has not appeared on disk yet (`Workspace::Missing` gives
        // `(None, None)`), keep the pre-seeded key and checkout rather than blanking them out.
        if key.is_none()
            && checkout.is_none()
            && let Some(existing) = known.get_mut(folder)
            && existing.seeded
            && existing.key.is_some()
        {
            existing.due = due;
            return false;
        }
        let before = known.get(folder).and_then(|entry| entry.key.clone());
        let changed =
            before != key || known.get(folder).and_then(|entry| entry.checkout.clone()) != checkout;
        known.insert(
            folder.to_owned(),
            Entry {
                key,
                checkout,
                seeded: false,
                due,
            },
        );
        changed
    }
}

/// One folder's key: None without a usable git remote; Err when the read failed or timed out.
pub async fn read_key(folder: PathBuf) -> Result<(Option<String>, Option<CardCheckout>), ()> {
    read_key_in(None, folder).await
}

/// Like [`read_key`], authorizing explicit `GIT_DIR` only for verified managed bare repositories
/// beneath `<data_dir>/repos` so bare-repo bootstrapped threads recover their key and checkout
/// from disk as well as after host restarts.
pub async fn read_key_in(
    data_dir: Option<&Path>,
    folder: PathBuf,
) -> Result<(Option<String>, Option<CardCheckout>), ()> {
    let base_git = goat2_host_worktree::git::Git::default();
    let git = match data_dir {
        Some(dir) => {
            goat2_host_worktree::managed_repo::git_for_verified_root(&base_git, dir, &folder)
        }
        None => base_git,
    };
    // The reader checks the folder on a detached thread under its own bound and bounds each git call.
    let read = async {
        let checkout = resolve_main_checkout(&git, &folder).await.map_err(|_| ())?;
        let key = if checkout.is_some() {
            resolve_repository_identity_probed(&git, &folder)
                .await
                .map_err(|_| ())?
                .map(|identity| identity.grouping_key().to_owned())
        } else {
            None
        };
        Ok((key, checkout))
    };
    tokio::time::timeout(READ_TIMEOUT, read)
        .await
        .map_err(|_| ())?
}

/// The due folders of these cards, each held for its read.
pub fn take_due<'a>(
    keys: &RepositoryKeys,
    cards: impl IntoIterator<Item = &'a ThreadCard>,
) -> Vec<String> {
    let now = Instant::now();
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for card in cards {
        if card.machine.is_some() {
            continue;
        }
        let Some(folder) = folder_of(card) else {
            continue;
        };
        if seen.insert(folder) && keys.due(folder, now) {
            keys.hold(folder);
            out.push(folder.to_owned());
        }
    }
    out
}
